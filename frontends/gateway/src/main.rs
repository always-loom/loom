//! Telegram and Discord gateway with allowlists and a Plan session per request.
mod transport;

use loom_core::{Core, CoreBuilder};
use loom_protocol::{
    event::{Event, FinishReason},
    op::{Op, UserInput},
};
use std::{error::Error, time::Duration};
use transport::Transport;

const FAILED: &str = "Loom could not complete the request.";
const MAX_REPLY: usize = 16_000;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = std::env::args()
        .nth(1)
        .ok_or("Usage: loom-gateway telegram|discord")?;
    let transport = Transport::from_env(&mode)?;
    let core = CoreBuilder::discover()?.build()?;
    tokio::select! {
        result = run(transport, &core) => result?,
        signal = tokio::signal::ctrl_c() => signal?,
    }
    Ok(())
}

async fn run(mut transport: Transport, core: &Core) -> Result<(), transport::ApiError> {
    loop {
        match transport.poll().await {
            Ok(prompts) => {
                for prompt in prompts {
                    let answer = answer(core, prompt).await.unwrap_or_else(|| FAILED.into());
                    if let Err(error) = transport.reply(&answer).await {
                        if let Some(delay) = error.retry_delay() {
                            eprintln!("gateway failed to send a reply: {error}");
                            tokio::time::sleep(delay).await;
                        } else {
                            return Err(error);
                        }
                    }
                }
                transport.wait_next_poll().await;
            }
            Err(error) => {
                let Some(delay) = error.retry_delay() else {
                    return Err(error);
                };
                eprintln!("gateway failed to fetch messages: {error}");
                tokio::time::sleep(delay).await;
            }
        }
    }
}

async fn answer(core: &Core, prompt: String) -> Option<String> {
    let session = core.new_plan_only_session().await.ok()?;
    let handle = session.handle();
    let mut subscriber = handle.subscribe();
    handle
        .submit(Op::UserInput(UserInput::text(prompt)))
        .await
        .ok()?;
    let answer = tokio::time::timeout(Duration::from_secs(180), async {
        let mut text = String::new();
        while let Ok(event) = subscriber.recv().await {
            match event {
                Event::TextDelta { text: delta, .. } => {
                    let mut limit = (MAX_REPLY - text.len()).min(delta.len());
                    while !delta.is_char_boundary(limit) {
                        limit -= 1;
                    }
                    text.push_str(&delta[..limit]);
                }
                Event::TurnFinished {
                    reason: FinishReason::Completed,
                    ..
                } if !text.trim().is_empty() => return Some(text),
                Event::TurnFinished { .. } | Event::ShutdownComplete => break,
                _ => {}
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    let _ = handle.submit(Op::Shutdown).await;
    answer
}
