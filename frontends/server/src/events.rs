//! Bridge JSON messages to a single runtime session.
use axum::extract::ws::{Message, WebSocket};
use loom_core::Core;
use loom_protocol::{
    event::Event,
    op::{Approval, Op, UserInput},
};
use serde::Deserialize;
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientOp {
    UserInput { text: String },
    Interrupt,
    ApprovalDecision { call_id: String, decision: Approval },
    Shutdown,
}

pub async fn bridge(mut socket: WebSocket, core: Arc<Core>, stop: CancellationToken) {
    let Ok(session) = core.new_session(None).await else {
        send_error(&mut socket, "session unavailable").await;
        return;
    };
    let handle = session.handle();
    let mut events = handle.subscribe();
    let mut active = false;
    let idle = tokio::time::sleep(Duration::from_secs(1800));
    tokio::pin!(idle);
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = &mut idle => break,
            incoming = socket.recv() => {
                let op = match incoming {
                    Some(Ok(Message::Text(raw))) => match serde_json::from_str(&raw) {
                        Ok(ClientOp::UserInput { text }) if !active && !text.trim().is_empty() => {
                            active = true;
                            Op::UserInput(UserInput::text(text))
                        }
                        Ok(ClientOp::Interrupt) => Op::Interrupt,
                        Ok(ClientOp::ApprovalDecision { call_id, decision: Approval::AllowForSession }) => {
                            Op::ApprovalDecision { call_id, decision: Approval::Allow }
                        }
                        Ok(ClientOp::ApprovalDecision { call_id, decision }) => Op::ApprovalDecision { call_id, decision },
                        Ok(ClientOp::Shutdown) => break,
                        _ => {
                            if !send_error(&mut socket, "invalid operation or a turn is already active").await {
                                break;
                            }
                            continue;
                        }
                    },
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                };
                if !matches!(timeout(Duration::from_secs(5), handle.submit(op)).await, Ok(Ok(()))) {
                    break;
                }
            }
            incoming = events.recv() => {
                let Ok(mut event) = incoming else { break };
                if matches!(event, Event::ShutdownComplete) {
                    break;
                }
                if matches!(event, Event::TurnFinished { .. }) {
                    active = false;
                }
                if matches!(event, Event::Error { .. }) {
                    event = Event::Error { message: "turn execution failed".into() };
                }
                if !send(&mut socket, &event).await {
                    break;
                }
            }
        }
        idle.as_mut()
            .reset(tokio::time::Instant::now() + Duration::from_secs(1800));
    }
    // Dropping the handle also closes the runtime channel when the client disconnects.
    let _ = timeout(Duration::from_secs(5), handle.submit(Op::Shutdown)).await;
    let _ = timeout(Duration::from_secs(5), socket.send(Message::Close(None))).await;
}

async fn send(socket: &mut WebSocket, event: &Event) -> bool {
    let Ok(serialized) = serde_json::to_string(event) else {
        return false;
    };
    matches!(
        timeout(
            Duration::from_secs(10),
            socket.send(Message::Text(serialized.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn send_error(socket: &mut WebSocket, text: &str) -> bool {
    send(
        socket,
        &Event::Error {
            message: text.into(),
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_text_and_rejects_client_supplied_attachments() {
        assert!(
            serde_json::from_str::<ClientOp>(r#"{"type":"user_input","text":"hello"}"#).is_ok()
        );
        assert!(serde_json::from_str::<ClientOp>(
            r#"{"type":"user_input","text":"hello","attachments":[]}"#
        )
        .is_err());
    }
}
