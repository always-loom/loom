//! Adapter ACP stdio untuk sesi runtime Loom.
use crate::protocol::*;
use agent_client_protocol::{
    schema::ProtocolVersion, v1::ConnectionTo, Agent, Client, Error, Stdio,
};
use async_trait::async_trait;
use loom_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
};
use loom_runtime::SessionHandle;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[async_trait]
pub trait SessionFactory: Send + Sync + 'static {
    fn workspace(&self) -> &Path;
    async fn create(&self) -> loom_protocol::Result<(String, SessionHandle)>;
}

struct Session {
    handle: SessionHandle,
    turn: Semaphore,
    _slot: OwnedSemaphorePermit,
}

type Sessions = Arc<Mutex<HashMap<SessionId, Arc<Session>>>>;

fn find(sessions: &Sessions, id: &SessionId) -> Result<Arc<Session>, Error> {
    sessions
        .lock()
        .map_err(|_| Error::internal_error())?
        .get(id)
        .cloned()
        .ok_or_else(Error::invalid_params)
}

pub async fn serve(factory: Arc<dyn SessionFactory>) -> Result<(), Error> {
    let sessions: Sessions = Arc::default();
    let new = sessions.clone();
    let prompt = sessions.clone();
    let cancel = sessions.clone();
    let slots = Arc::new(Semaphore::new(32));
    Agent
        .v1()
        .name("loom")
        .on_close(async move |_| {
            let closed =
                std::mem::take(&mut *sessions.lock().map_err(|_| Error::internal_error())?);
            for session in closed.into_values() {
                let _ = session.handle.submit(Op::Shutdown).await;
            }
            Ok(())
        })
        .on_receive_request(
            async |_: InitializeRequest, responder, _| {
                responder.respond(
                    InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(AgentCapabilities::new()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: NewSessionRequest, responder, _| {
                if !request.mcp_servers.is_empty() {
                    return Err(Error::invalid_params());
                }
                let cwd = workspace_path(request.cwd).await?;
                if cwd != factory.workspace() {
                    return Err(Error::invalid_params());
                }
                let slot = slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Error::internal_error())?;
                let (id, handle) = factory
                    .create()
                    .await
                    .map_err(|_| Error::internal_error())?;
                let id = SessionId::new(id);
                let mut sessions = new.lock().map_err(|_| Error::internal_error())?;
                sessions.insert(
                    id.clone(),
                    Arc::new(Session {
                        handle,
                        turn: Semaphore::new(1),
                        _slot: slot,
                    }),
                );
                responder.respond(NewSessionResponse::new(id))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: PromptRequest, responder, connection| {
                let session = find(&prompt, &request.session_id)?;
                let _active = session
                    .turn
                    .try_acquire()
                    .map_err(|_| Error::invalid_params())?;
                let text = prompt_text(request.prompt)?;
                let mut events = session.handle.subscribe();
                session
                    .handle
                    .submit(Op::UserInput(UserInput::text(text)))
                    .await
                    .map_err(|_| Error::internal_error())?;
                let result = run_prompt(
                    &request.session_id,
                    &session.handle,
                    &mut events,
                    &connection,
                )
                .await;
                if result.is_err() {
                    let _ = session.handle.submit(Op::Interrupt).await;
                    // Konsumsi akhir turn sebelum permit dapat dipakai prompt berikutnya.
                    let stopped = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                        loop {
                            match events.recv().await {
                                Ok(Event::TurnFinished { .. } | Event::ShutdownComplete)
                                | Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                                _ => {}
                            }
                        }
                    })
                    .await;
                    if stopped.is_err() {
                        prompt
                            .lock()
                            .map_err(|_| Error::internal_error())?
                            .remove(&request.session_id);
                        let _ = session.handle.submit(Op::Shutdown).await;
                    }
                }
                responder.respond(PromptResponse::new(
                    result?.ok_or_else(Error::internal_error)?,
                ))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |notification: CancelNotification, _| {
                if let Ok(session) = find(&cancel, &notification.session_id) {
                    let _ = session.handle.submit(Op::Interrupt).await;
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await
}

async fn workspace_path(path: PathBuf) -> Result<PathBuf, Error> {
    if !path.is_absolute() {
        return Err(Error::invalid_params());
    }
    tokio::fs::canonicalize(path)
        .await
        .map_err(|_| Error::invalid_params())
}

fn prompt_text(blocks: Vec<ContentBlock>) -> Result<String, Error> {
    let mut text = String::new();
    for block in blocks {
        let ContentBlock::Text(block) = block else {
            return Err(Error::invalid_params());
        };
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&block.text);
        if text.len() > 65536 {
            return Err(Error::invalid_params());
        }
    }
    if text.trim().is_empty() {
        return Err(Error::invalid_params());
    }
    Ok(text)
}

async fn run_prompt(
    session_id: &SessionId,
    handle: &SessionHandle,
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    connection: &ConnectionTo<Client>,
) -> Result<Option<StopReason>, Error> {
    let notify =
        |update| connection.send_notification(SessionNotification::new(session_id.clone(), update));
    let mut pending = VecDeque::new();
    loop {
        let event = match pending.pop_front() {
            Some(event) => event,
            None => events.recv().await.map_err(|_| Error::internal_error())?,
        };
        match event {
            Event::TextDelta { text, .. } => notify(SessionUpdate::AgentMessageChunk(
                ContentChunk::new(ContentBlock::Text(TextContent::new(text))),
            ))?,
            Event::ToolCallBegin {
                turn_id,
                call_id,
                name,
            } => {
                notify(SessionUpdate::ToolCall(
                    ToolCall::new(format!("{turn_id}:{call_id}"), name.as_str())
                        .name(name.clone())
                        .status(ToolCallStatus::InProgress),
                ))?;
            }
            Event::ToolCallEnd {
                turn_id,
                call_id,
                ok,
            } => {
                let status = if ok {
                    ToolCallStatus::Completed
                } else {
                    ToolCallStatus::Failed
                };
                notify(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    format!("{turn_id}:{call_id}"),
                    ToolCallUpdateFields::new().status(status),
                )))?;
            }
            Event::ApprovalRequested {
                call_id,
                summary,
                diff,
                ..
            } => {
                let input = diff.map(|diff| serde_json::json!({"diff":diff}));
                notify(SessionUpdate::ToolCall(
                    ToolCall::new(call_id.clone(), summary.as_str())
                        .status(ToolCallStatus::Pending)
                        .raw_input(input.clone()),
                ))?;
                let update = ToolCallUpdate::new(
                    call_id.clone(),
                    ToolCallUpdateFields::new().title(summary).raw_input(input),
                );
                let request = RequestPermissionRequest::new(
                    session_id.clone(),
                    update,
                    vec![
                        PermissionOption::new(
                            "allow",
                            "Izinkan sekali",
                            PermissionOptionKind::AllowOnce,
                        ),
                        PermissionOption::new("deny", "Tolak", PermissionOptionKind::RejectOnce),
                    ],
                );
                let permission = connection.send_request(request).block_task();
                tokio::pin!(permission);
                let decision = loop {
                    tokio::select! {
                        response = &mut permission => break match response {
                            Ok(response) if matches!(response.outcome, RequestPermissionOutcome::Selected(ref option) if option.option_id == PermissionOptionId::new("allow")) => Approval::Allow,
                            _ => Approval::Deny,
                        },
                        event = events.recv() => {
                            match event.map_err(|_| Error::internal_error())? {
                                Event::TurnFinished { reason, .. } => {
                                    notify(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                                        call_id,
                                        ToolCallUpdateFields::new().status(ToolCallStatus::Failed),
                                    )))?;
                                    return Ok(stop_reason(reason));
                                }
                                Event::ShutdownComplete => return Ok(None),
                                event if pending.len() < 1024 => pending.push_back(event),
                                _ => return Err(Error::internal_error()),
                            }
                        }
                    }
                };
                handle
                    .submit(Op::ApprovalDecision {
                        call_id: call_id.clone(),
                        decision,
                    })
                    .await
                    .map_err(|_| Error::internal_error())?;
                let status = if decision == Approval::Allow {
                    ToolCallStatus::Completed
                } else {
                    ToolCallStatus::Failed
                };
                notify(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    call_id,
                    ToolCallUpdateFields::new().status(status),
                )))?;
            }
            Event::TurnFinished { reason, .. } => return Ok(stop_reason(reason)),
            Event::ShutdownComplete => return Ok(None),
            _ => {}
        }
    }
}

fn stop_reason(reason: FinishReason) -> Option<StopReason> {
    match reason {
        FinishReason::Interrupted => Some(StopReason::Cancelled),
        FinishReason::Completed => Some(StopReason::EndTurn),
        FinishReason::Failed => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_nonempty_text_only() {
        assert_eq!(
            prompt_text(vec![ContentBlock::Text(TextContent::new("halo"))]).unwrap(),
            "halo"
        );
        assert!(prompt_text(Vec::new()).is_err());
    }
}
