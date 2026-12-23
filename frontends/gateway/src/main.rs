//! Telegram and Discord gateway with allowlists and a Plan session per request.
mod transport;

use nonius_core::{Core, CoreBuilder};
use nonius_protocol::{
    event::{Event, FinishReason},
    op::{Op, UserInput},
};
use std::{collections::VecDeque, error::Error, time::Duration};
use transport::Transport;

const FAILED: &str = "Nonius could not complete the request.";
const MAX_REPLY: usize = 16_000;
const MAX_PENDING_MESSAGES: usize = 32;

fn push_bounded(queued: &mut VecDeque<String>, message: String, limit: usize) -> bool {
    if queued.len() >= limit {
        return false;
    }
    queued.push_back(message);
    true
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    if let Some(code) = nonius_core::run_sandbox_worker() {
        std::process::exit(code);
    }
    let mode = std::env::args()
        .nth(1)
        .ok_or("Usage: nonius-gateway telegram|discord")?;
    let transport = Transport::from_env(&mode)?;
    let mut core = CoreBuilder::discover()?.build()?;
    tokio::select! {
        result = run(transport, &mut core) => result?,
        signal = tokio::signal::ctrl_c() => signal?,
    }
    Ok(())
}

async fn run(mut transport: Transport, core: &mut Core) -> Result<(), transport::ApiError> {
    let mut queued = VecDeque::new();
    loop {
        while let Some(prompt) = queued.pop_front() {
            let answer = answer(core, prompt, &mut transport, &mut queued)
                .await
                .unwrap_or_else(|| FAILED.into());
            if let Err(error) = transport.reply(&answer).await {
                if let Some(delay) = error.retry_delay() {
                    eprintln!("gateway failed to send a reply: {error}");
                    tokio::time::sleep(delay).await;
                } else {
                    return Err(error);
                }
            }
        }
        match transport.poll().await {
            Ok(prompts) => {
                for text in prompts.into_iter().filter(|text| !is_answer_command(text)) {
                    let _ = push_bounded(&mut queued, text, MAX_PENDING_MESSAGES);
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

async fn answer(
    core: &mut Core,
    prompt: String,
    transport: &mut Transport,
    queued: &mut VecDeque<String>,
) -> Option<String> {
    if let Some(reply) = handle_gateway_command(core, prompt.trim()) {
        return Some(reply);
    }
    let session = core.new_gateway_session().await.ok()?;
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
                Event::QuestionRequested {
                    call_id,
                    question,
                    options,
                    allow_custom,
                } => {
                    let answer = gateway_question(
                        transport,
                        queued,
                        &call_id,
                        &question,
                        &options,
                        allow_custom,
                    )
                    .await;
                    handle
                        .submit(Op::QuestionResponse { call_id, answer })
                        .await
                        .ok()?;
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

fn is_answer_command(text: &str) -> bool {
    text.split_whitespace().next() == Some("/answer")
}

fn question_response(
    text: &str,
    id: &str,
    options: &[String],
    allow_custom: bool,
) -> Option<Option<String>> {
    let arguments = text.trim().strip_prefix("/answer ")?;
    let (submitted, answer) = arguments.trim_start().split_once(char::is_whitespace)?;
    if submitted != id {
        return None;
    }
    let answer = answer.trim();
    if answer == "cancel" {
        return Some(None);
    }
    if let Ok(number) = answer.parse::<usize>() {
        return number
            .checked_sub(1)
            .and_then(|index| options.get(index))
            .cloned()
            .map(Some);
    }
    let custom = answer.strip_prefix("text ")?.trim();
    (allow_custom && !custom.is_empty() && custom.chars().count() <= 2000)
        .then(|| Some(custom.to_owned()))
}

async fn gateway_question(
    transport: &mut Transport,
    queued: &mut VecDeque<String>,
    id: &str,
    question: &str,
    options: &[String],
    allow_custom: bool,
) -> Option<String> {
    use std::fmt::Write;
    let mut message = question.to_owned();
    for (index, option) in options.iter().enumerate() {
        let _ = write!(message, "\n{}. {option}", index + 1);
    }
    let _ = write!(message, "\n/answer {id} <number> or /answer {id} cancel");
    if allow_custom {
        let _ = write!(message, "\n/answer {id} text <your answer>");
    }
    transport.reply(&message).await.ok()?;
    loop {
        match transport.poll().await {
            Ok(messages) => {
                let mut response = None;
                let mut dropped = false;
                for message in messages {
                    if is_answer_command(&message) {
                        if response.is_none() {
                            response = question_response(&message, id, options, allow_custom);
                        }
                    } else if !push_bounded(queued, message, MAX_PENDING_MESSAGES) {
                        dropped = true;
                    }
                }
                if dropped {
                    let _ = transport
                        .reply("Too many pending messages; excess messages were dropped.")
                        .await;
                }
                if let Some(answer) = response {
                    return answer;
                }
            }
            Err(error) => tokio::time::sleep(error.retry_delay()?).await,
        }
        transport.wait_next_poll().await;
    }
}

enum GatewayCommand<'a> {
    Compact,
    ListModels,
    SwitchModel(&'a str),
    ListProviders,
}

const ADD_PROVIDER_DISABLED: &str =
    "Dynamic provider creation is disabled on the gateway; configure providers locally.";

fn parse_gateway_command(command: &str) -> Option<Result<GatewayCommand<'_>, String>> {
    if command == "/compact" {
        return Some(Ok(GatewayCommand::Compact));
    }
    if command == "/model" {
        return Some(Ok(GatewayCommand::ListModels));
    }
    if let Some(model) = command.strip_prefix("/model ").map(str::trim) {
        if model.is_empty() {
            return Some(Err("Usage: /model <id>".into()));
        }
        return Some(Ok(GatewayCommand::SwitchModel(model)));
    }
    if command == "/provider" || command == "/provider list" {
        return Some(Ok(GatewayCommand::ListProviders));
    }
    if command == "/provider add" || command.starts_with("/provider add ") {
        return Some(Err(ADD_PROVIDER_DISABLED.into()));
    }
    None
}

fn handle_gateway_command(core: &mut Core, command: &str) -> Option<String> {
    let parsed = match parse_gateway_command(command)? {
        Ok(parsed) => parsed,
        Err(usage) => return Some(usage),
    };
    Some(match parsed {
        GatewayCommand::Compact => {
            "Gateway sessions are stateless per message; there is no persistent history to compact."
                .into()
        }
        GatewayCommand::ListModels => {
            let models = core.available_models();
            if models.is_empty() {
                "No models are configured.".into()
            } else {
                models.join("\n")
            }
        }
        GatewayCommand::SwitchModel(model) => match core.set_default_model(model) {
            Ok(()) => format!("Default model set to '{model}'."),
            Err(error) => format!("Failed to switch model: {error}"),
        },
        GatewayCommand::ListProviders => {
            let providers = core.configured_providers();
            if providers.is_empty() {
                "No providers are configured.".into()
            } else {
                providers
                    .into_iter()
                    .map(|choice| match choice.base_url {
                        Some(url) => format!("{} ({url})", choice.id),
                        None => choice.id,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_replies_are_bound_to_the_active_question() {
        let options = vec!["First".into(), "Second".into()];
        assert_eq!(
            question_response("/answer a 2", "a", &options, false),
            Some(Some("Second".into()))
        );
        assert_eq!(question_response("/answer b 1", "a", &options, true), None);
        assert_eq!(question_response("/answer a 0", "a", &options, true), None);
        assert_eq!(
            question_response("/answer a text choice", "a", &options, false),
            None
        );
        assert_eq!(
            question_response("/answer a text choice", "a", &options, true),
            Some(Some("choice".into()))
        );
        assert_eq!(
            question_response("/answer a cancel", "a", &options, true),
            Some(None)
        );
    }

    #[test]
    fn gateway_parses_model_provider_and_compact_commands() {
        assert!(matches!(
            parse_gateway_command("/compact"),
            Some(Ok(GatewayCommand::Compact))
        ));
        assert!(matches!(
            parse_gateway_command("/model"),
            Some(Ok(GatewayCommand::ListModels))
        ));
        assert!(matches!(
            parse_gateway_command("/model gpt-4o"),
            Some(Ok(GatewayCommand::SwitchModel("gpt-4o")))
        ));
        assert!(matches!(
            parse_gateway_command("/provider list"),
            Some(Ok(GatewayCommand::ListProviders))
        ));
        assert_eq!(
            parse_gateway_command("/provider add custom-anthropic claude-sonnet-4-5 https://proxy.example ANTHROPIC_KEY")
                .and_then(Result::err),
            Some(ADD_PROVIDER_DISABLED.into())
        );
        assert_eq!(
            parse_gateway_command("/provider add").and_then(Result::err),
            Some(ADD_PROVIDER_DISABLED.into())
        );
        assert!(parse_gateway_command("hello").is_none());
    }

    #[test]
    fn push_bounded_rejects_excess_pending_messages() {
        let mut queued = VecDeque::new();
        for i in 0..MAX_PENDING_MESSAGES {
            assert!(push_bounded(
                &mut queued,
                format!("msg-{i}"),
                MAX_PENDING_MESSAGES
            ));
        }
        assert_eq!(queued.len(), MAX_PENDING_MESSAGES);
        assert!(!push_bounded(
            &mut queued,
            "overflow".into(),
            MAX_PENDING_MESSAGES
        ));
        assert_eq!(queued.len(), MAX_PENDING_MESSAGES);
        assert_eq!(queued.front().map(String::as_str), Some("msg-0"));
    }
}
