//! Telegram and Discord gateway with allowlists and a Plan session per request.
mod transport;

use loom_core::{AddProviderRequest, Core, CoreBuilder, Credential, Preset};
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
    let mut core = CoreBuilder::discover()?.build()?;
    tokio::select! {
        result = run(transport, &mut core) => result?,
        signal = tokio::signal::ctrl_c() => signal?,
    }
    Ok(())
}

async fn run(mut transport: Transport, core: &mut Core) -> Result<(), transport::ApiError> {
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

async fn answer(core: &mut Core, prompt: String) -> Option<String> {
    if let Some(reply) = handle_gateway_command(core, prompt.trim()) {
        return Some(reply);
    }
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

enum GatewayCommand<'a> {
    Compact,
    ListModels,
    SwitchModel(&'a str),
    ListProviders,
    AddProvider {
        preset: Preset,
        model: &'a str,
        endpoint: Option<String>,
        credential: Credential,
    },
}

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
    if let Some(rest) = command.strip_prefix("/provider add ").map(str::trim) {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() < 2 {
            return Some(Err(
                "Usage: /provider add <preset> <model> [endpoint] [key_env]".into(),
            ));
        }
        let preset = match Preset::parse(parts[0]) {
            Ok(preset) => preset,
            Err(error) => return Some(Err(format!("Invalid preset: {error}"))),
        };
        let model = parts[1];
        let endpoint = parts.get(2).map(|value| (*value).to_owned());
        let credential = match parts.get(3) {
            Some(var) => Credential::Env((*var).to_owned()),
            None => Credential::Existing,
        };
        return Some(Ok(GatewayCommand::AddProvider {
            preset,
            model,
            endpoint,
            credential,
        }));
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
        GatewayCommand::AddProvider {
            preset,
            model,
            endpoint,
            credential,
        } => {
            let request = AddProviderRequest {
                preset,
                endpoint,
                id: None,
                credential,
            };
            match core.add_provider(&request, model) {
                Ok(outcome) => format!(
                    "Configured provider '{}' with model '{}'.",
                    outcome.provider_id, outcome.model
                ),
                Err(error) => format!("Failed to add provider: {error}"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(matches!(
            parse_gateway_command("/provider add custom-anthropic claude-sonnet-4-5 https://proxy.example ANTHROPIC_KEY"),
            Some(Ok(GatewayCommand::AddProvider {
                preset: Preset::CustomAnthropic,
                model: "claude-sonnet-4-5",
                ..
            }))
        ));
        assert!(parse_gateway_command("hello").is_none());
    }
}
