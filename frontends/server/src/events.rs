//! Bridge JSON messages to a single runtime session.
use axum::extract::ws::{Message, WebSocket};
use nonius_core::Core;
use nonius_protocol::{
    event::Event,
    op::{Approval, Op, UserInput},
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::{sync::RwLock, time::timeout};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientOp {
    UserInput {
        text: String,
    },
    Interrupt,
    ApprovalDecision {
        call_id: String,
        decision: Approval,
    },
    Compact,
    ListModels,
    SwitchModel {
        model: String,
    },
    #[allow(dead_code)]
    AddProvider {
        preset: String,
        endpoint: Option<String>,
        id: Option<String>,
        key: Option<String>,
        key_env: Option<String>,
        model: String,
    },
    Shutdown,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ControlEvent {
    Models { models: Vec<String> },
    ModelSwitched { model: String },
}

const ADD_PROVIDER_DISABLED: &str =
    "dynamic provider creation is disabled on remote WebSocket; configure providers locally";

fn rejected_client_op(op: &ClientOp) -> Option<&'static str> {
    match op {
        ClientOp::AddProvider { .. } => Some(ADD_PROVIDER_DISABLED),
        _ => None,
    }
}

pub async fn bridge(mut socket: WebSocket, core: Arc<RwLock<Core>>, stop: CancellationToken) {
    let Ok(mut session) = core.read().await.new_plan_only_session().await else {
        send_error(&mut socket, "session unavailable").await;
        return;
    };
    let mut handle = session.handle().clone();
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
                    Some(Ok(Message::Text(raw))) => {
                        idle.as_mut()
                            .reset(tokio::time::Instant::now() + Duration::from_secs(1800));
                        match serde_json::from_str(&raw) {
                            Ok(ClientOp::UserInput { text }) if !active && !text.trim().is_empty() => {
                                active = true;
                                Op::UserInput(UserInput::text(text))
                            }
                            Ok(ClientOp::Interrupt) => Op::Interrupt,
                            Ok(ClientOp::ApprovalDecision { call_id, decision: Approval::AllowForSession | Approval::TrustPath }) => {
                                Op::ApprovalDecision { call_id, decision: Approval::Allow }
                            }
                            Ok(ClientOp::ApprovalDecision { call_id, decision }) => Op::ApprovalDecision { call_id, decision },
                            Ok(ClientOp::Compact) if !active => Op::Compact,
                            Ok(ClientOp::ListModels) => {
                                let models = core.read().await.available_models();
                                if !send(&mut socket, &ControlEvent::Models { models }).await {
                                    break;
                                }
                                continue;
                            }
                            Ok(ClientOp::SwitchModel { model }) if !active => {
                                let session_id = session.session_id().to_owned();
                                let switched = core.read().await.session_with_model(&session_id, &model).await;
                                match switched {
                                    Ok(new_session) => {
                                        let _ = timeout(Duration::from_secs(5), handle.submit(Op::Shutdown)).await;
                                        session = new_session;
                                        handle = session.handle().clone();
                                        events = handle.subscribe();
                                        if !send(&mut socket, &ControlEvent::ModelSwitched { model }).await {
                                            break;
                                        }
                                    }
                                    Err(error) => {
                                        if !send_error(&mut socket, &error.to_string()).await {
                                            break;
                                        }
                                    }
                                }
                                continue;
                            }
                            Ok(op @ ClientOp::AddProvider { .. }) => {
                                if let Some(message) = rejected_client_op(&op) {
                                    if !send_error(&mut socket, message).await {
                                        break;
                                    }
                                }
                                continue;
                            }
                            Ok(ClientOp::Shutdown) => break,
                            _ => {
                                if !send_error(&mut socket, "invalid operation or a turn is already active").await {
                                    break;
                                }
                                continue;
                            }
                        }
                    }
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
    }
    // Dropping the handle also closes the runtime channel when the client disconnects.
    let _ = timeout(Duration::from_secs(5), handle.submit(Op::Shutdown)).await;
    let _ = timeout(Duration::from_secs(5), socket.send(Message::Close(None))).await;
}

async fn send<T: Serialize>(socket: &mut WebSocket, event: &T) -> bool {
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
        assert!(serde_json::from_str::<ClientOp>(r#"{"type":"compact"}"#).is_ok());
        assert!(serde_json::from_str::<ClientOp>(r#"{"type":"list_models"}"#).is_ok());
        assert!(
            serde_json::from_str::<ClientOp>(r#"{"type":"switch_model","model":"gpt-4o"}"#).is_ok()
        );
        let add: ClientOp = serde_json::from_str(
            r#"{"type":"add_provider","preset":"ollama","model":"llama3.2"}"#,
        )
        .unwrap();
        assert_eq!(rejected_client_op(&add), Some(ADD_PROVIDER_DISABLED));
    }
}
