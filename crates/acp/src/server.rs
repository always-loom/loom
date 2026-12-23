//! ACP stdio adapter for Nonius runtime sessions.
use crate::protocol::*;
use agent_client_protocol::{
    schema::ProtocolVersion, v1::ConnectionTo, Agent, Client, ConnectTo, Error, Stdio,
};
use async_trait::async_trait;
use nonius_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
    NoniusError,
};
use nonius_runtime::SessionHandle;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore};

#[async_trait]
pub trait SessionFactory: Send + Sync + 'static {
    fn workspace(&self) -> &Path;
    async fn create(&self) -> nonius_protocol::Result<(String, SessionHandle)>;

    async fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn switch_model(
        &self,
        _session_id: &str,
        _model_id: &str,
    ) -> nonius_protocol::Result<SessionHandle> {
        Err(NoniusError::Config("model switching is unsupported".into()))
    }

    async fn providers(&self) -> Vec<String> {
        Vec::new()
    }

    async fn add_provider(
        &self,
        _preset: &str,
        _model: &str,
        _endpoint: Option<&str>,
        _key_env: Option<&str>,
    ) -> nonius_protocol::Result<String> {
        Err(NoniusError::Config(
            "adding providers is unsupported".into(),
        ))
    }
}

struct Session {
    handle: RwLock<SessionHandle>,
    turn: Arc<Semaphore>,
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
    serve_on(factory, Stdio::new()).await
}

async fn serve_on(
    factory: Arc<dyn SessionFactory>,
    transport: impl ConnectTo<Agent> + 'static,
) -> Result<(), Error> {
    let sessions: Sessions = Arc::default();
    let new = sessions.clone();
    let prompt = sessions.clone();
    let cancel = sessions.clone();
    let factory_new = Arc::clone(&factory);
    let factory_prompt = Arc::clone(&factory);
    let forms = Arc::new(AtomicBool::new(false));
    let initialize_forms = Arc::clone(&forms);
    let slots = Arc::new(Semaphore::new(32));
    Agent
        .v1()
        .name("nonius")
        .on_close(async move |_| {
            let closed =
                std::mem::take(&mut *sessions.lock().map_err(|_| Error::internal_error())?);
            for session in closed.into_values() {
                let handle = session.handle.read().await.clone();
                let _ = handle.submit(Op::Shutdown).await;
            }
            Ok(())
        })
        .on_receive_request(
            async move |request: InitializeRequest, responder, _| {
                initialize_forms.store(
                    request
                        .client_capabilities
                        .elicitation
                        .is_some_and(|capability| capability.form.is_some()),
                    Ordering::Relaxed,
                );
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
                if cwd != factory_new.workspace() {
                    return Err(Error::invalid_params());
                }
                let slot = slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Error::internal_error())?;
                let (id, handle) = factory_new
                    .create()
                    .await
                    .map_err(|_| Error::internal_error())?;
                let id = SessionId::new(id);
                let mut sessions = new.lock().map_err(|_| Error::internal_error())?;
                sessions.insert(
                    id.clone(),
                    Arc::new(Session {
                        handle: RwLock::new(handle),
                        turn: Arc::new(Semaphore::new(1)),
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
                let active = session
                    .turn
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Error::invalid_params())?;
                let text = prompt_text(request.prompt)?;
                let trimmed = text.trim().to_owned();
                if matches!(trimmed.as_str(), "/compact")
                    || trimmed == "/model"
                    || trimmed.starts_with("/model ")
                    || trimmed == "/provider"
                    || trimmed.starts_with("/provider ")
                {
                    let factory_cmd = Arc::clone(&factory_prompt);
                    let client = connection.clone();
                    return connection.spawn(async move {
                        let _active = active;
                        let reply = handle_slash_command(
                            &trimmed,
                            &request.session_id,
                            &session,
                            factory_cmd.as_ref(),
                        )
                        .await;
                        match reply {
                            Ok(message) => {
                                let _ = client.send_notification(SessionNotification::new(
                                    request.session_id,
                                    SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                        ContentBlock::Text(TextContent::new(message)),
                                    )),
                                ));
                                responder.respond(PromptResponse::new(StopReason::EndTurn))
                            }
                            Err(error) => responder.respond_with_error(error),
                        }
                    });
                }
                let handle = session.handle.read().await.clone();
                let mut events = handle.subscribe();
                handle
                    .submit(Op::UserInput(UserInput::text(text)))
                    .await
                    .map_err(|_| Error::internal_error())?;
                let prompt = prompt.clone();
                let client = connection.clone();
                let form_supported = forms.load(Ordering::Relaxed);
                // The SDK runs callbacks sequentially. Run turns in a connection task
                // so cancellation and permission responses can arrive during an active turn.
                connection.spawn(async move {
                    let _active = active;
                    let result = run_prompt(
                        &request.session_id,
                        &handle,
                        &mut events,
                        &client,
                        form_supported,
                    )
                    .await;
                    if result.is_err() {
                        let _ = handle.submit(Op::Interrupt).await;
                        // Wait for the turn to finish before releasing the permit for the next prompt.
                        let stopped =
                            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                                loop {
                                    match events.recv().await {
                                        Ok(
                                            Event::TurnFinished { .. } | Event::ShutdownComplete,
                                        )
                                        | Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                            break
                                        }
                                        _ => {}
                                    }
                                }
                            })
                            .await;
                        if stopped.is_err() {
                            if let Ok(mut sessions) = prompt.lock() {
                                sessions.remove(&request.session_id);
                            }
                            let _ = handle.submit(Op::Shutdown).await;
                        }
                    }
                    match result {
                        Ok(Some(reason)) => responder.respond(PromptResponse::new(reason)),
                        Ok(None) => responder.respond_with_error(Error::internal_error()),
                        Err(error) => responder.respond_with_error(error),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |notification: CancelNotification, _| {
                if let Ok(session) = find(&cancel, &notification.session_id) {
                    let handle = session.handle.read().await.clone();
                    let _ = handle.submit(Op::Interrupt).await;
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(transport)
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

async fn handle_slash_command(
    command: &str,
    session_id: &SessionId,
    session: &Session,
    factory: &dyn SessionFactory,
) -> Result<String, Error> {
    if command == "/compact" {
        let handle = session.handle.read().await.clone();
        let mut events = handle.subscribe();
        handle
            .submit(Op::Compact)
            .await
            .map_err(|_| Error::internal_error())?;
        loop {
            match events.recv().await.map_err(|_| Error::internal_error())? {
                Event::Compacted { before, after } => {
                    return Ok(if before == after {
                        format!("History is already compact ({before} messages).")
                    } else {
                        format!("Compacted history from {before} to {after} messages.")
                    });
                }
                Event::Error { message } => return Ok(format!("Compact failed: {message}")),
                Event::ShutdownComplete => return Err(Error::internal_error()),
                _ => {}
            }
        }
    }
    if command == "/model" {
        let models = factory.models().await;
        return Ok(if models.is_empty() {
            "No models are configured.".into()
        } else {
            models.join("\n")
        });
    }
    if let Some(model) = command.strip_prefix("/model ").map(str::trim) {
        if model.is_empty() {
            return Err(Error::invalid_params());
        }
        let new_handle = factory
            .switch_model(session_id.0.as_ref(), model)
            .await
            .map_err(|_| Error::invalid_params())?;
        let old_handle = {
            let mut guard = session.handle.write().await;
            std::mem::replace(&mut *guard, new_handle)
        };
        let _ = old_handle.submit(Op::Shutdown).await;
        return Ok(format!("Switched to model {model}."));
    }
    if command == "/provider" || command == "/provider list" {
        let providers = factory.providers().await;
        return Ok(if providers.is_empty() {
            "No providers are configured.".into()
        } else {
            providers.join("\n")
        });
    }
    if command == "/provider add" || command.starts_with("/provider add ") {
        return Ok(
            "Dynamic provider creation is disabled over ACP; configure providers locally.".into(),
        );
    }
    Ok("Usage: /compact | /model [id] | /provider [list]".into())
}

fn question_form(
    session: &SessionId,
    question: String,
    options: &[String],
    custom: bool,
) -> CreateElicitationRequest {
    let options = options
        .iter()
        .enumerate()
        .map(|(index, option)| EnumOption::new(index.to_string(), option))
        .chain(custom.then(|| EnumOption::new("custom", "Other")))
        .collect::<Vec<_>>();
    let mut schema = ElicitationSchema::new().property(
        "choice",
        StringPropertySchema::new()
            .title("Answer".to_owned())
            .one_of(options),
        true,
    );
    if custom {
        schema = schema.property(
            "custom",
            StringPropertySchema::new()
                .title("Other answer".to_owned())
                .max_length(2000),
            false,
        );
    }
    CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new(session.clone()), schema),
        question,
    )
}

fn form_answer(
    response: CreateElicitationResponse,
    options: &[String],
    custom: bool,
) -> Option<String> {
    let ElicitationAction::Accept(answer) = response.action else {
        return None;
    };
    let content = answer.content?;
    let ElicitationContentValue::String(choice) = content.get("choice")? else {
        return None;
    };
    if choice == "custom" && custom {
        let ElicitationContentValue::String(value) = content.get("custom")? else {
            return None;
        };
        let value = value.trim();
        return (!value.is_empty() && value.chars().count() <= 2000).then(|| value.to_owned());
    }
    choice
        .parse::<usize>()
        .ok()
        .and_then(|index| options.get(index))
        .cloned()
}

const APPROVAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

fn approval_from_response(response: Result<RequestPermissionResponse, Error>) -> Approval {
    match response {
        Ok(response)
            if matches!(
                response.outcome,
                RequestPermissionOutcome::Selected(ref option)
                    if option.option_id == PermissionOptionId::new("allow")
            ) =>
        {
            Approval::Allow
        }
        _ => Approval::Deny,
    }
}

async fn approval_with_timeout<F>(future: F, timeout: std::time::Duration) -> Approval
where
    F: std::future::Future<Output = Approval>,
{
    tokio::time::timeout(timeout, future)
        .await
        .unwrap_or(Approval::Deny)
}

async fn run_prompt(
    session_id: &SessionId,
    handle: &SessionHandle,
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    connection: &ConnectionTo<Client>,
    form_supported: bool,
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
            Event::QuestionRequested {
                call_id,
                question,
                options,
                allow_custom,
            } => {
                let answer = if form_supported {
                    let request = question_form(session_id, question, &options, allow_custom);
                    let response = connection.send_request(request).block_task();
                    tokio::pin!(response);
                    loop {
                        tokio::select! {
                            result = &mut response => break result.ok().and_then(|result| form_answer(result, &options, allow_custom)),
                            event = events.recv() => match event.map_err(|_| Error::internal_error())? {
                                Event::TurnFinished { reason, .. } => return Ok(stop_reason(reason)),
                                Event::ShutdownComplete => return Ok(None),
                                event if pending.len() < 1024 => pending.push_back(event),
                                _ => return Err(Error::internal_error()),
                            },
                        }
                    }
                } else {
                    None
                };
                handle
                    .submit(Op::QuestionResponse { call_id, answer })
                    .await
                    .map_err(|_| Error::internal_error())?;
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
                            "Allow once",
                            PermissionOptionKind::AllowOnce,
                        ),
                        PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
                    ],
                );
                let permission = approval_with_timeout(
                    async {
                        approval_from_response(connection.send_request(request).block_task().await)
                    },
                    APPROVAL_TIMEOUT,
                );
                tokio::pin!(permission);
                let decision = loop {
                    tokio::select! {
                        decision = &mut permission => break decision,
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
                let status = if decision == Approval::Allow {
                    ToolCallStatus::Completed
                } else {
                    ToolCallStatus::Failed
                };
                handle
                    .submit(Op::ApprovalDecision {
                        call_id: call_id.clone(),
                        decision,
                    })
                    .await
                    .map_err(|_| Error::internal_error())?;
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
    fn form_answers_validate_selected_options_and_custom_text() {
        let options = vec!["one".to_owned(), "two".to_owned()];
        let response = |choice: &str, custom: &str| {
            CreateElicitationResponse::new(
                ElicitationAcceptAction::new().content(
                    [
                        ("choice".into(), ElicitationContentValue::from(choice)),
                        ("custom".into(), ElicitationContentValue::from(custom)),
                    ]
                    .into_iter()
                    .collect::<std::collections::BTreeMap<_, _>>(),
                ),
            )
        };
        assert_eq!(
            form_answer(response("1", ""), &options, false),
            Some("two".into())
        );
        assert_eq!(form_answer(response("4", ""), &options, true), None);
        assert_eq!(
            form_answer(response("custom", " alternate "), &options, true),
            Some("alternate".into())
        );
        assert_eq!(
            form_answer(response("custom", "alternate"), &options, false),
            None
        );
    }

    #[test]
    fn accepts_nonempty_text_only() {
        assert_eq!(
            prompt_text(vec![ContentBlock::Text(TextContent::new("hello"))]).unwrap(),
            "hello"
        );
        assert!(prompt_text(Vec::new()).is_err());
    }

    struct WaitingTurn(Arc<tokio::sync::Notify>);

    #[async_trait]
    impl nonius_runtime::TurnRunner for WaitingTurn {
        async fn run_turn(
            &self,
            context: nonius_runtime::TurnContext,
            _: UserInput,
        ) -> nonius_protocol::Result<()> {
            self.0.notify_one();
            context.cancel.cancelled().await;
            Ok(())
        }
    }

    struct TestFactory {
        root: PathBuf,
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl SessionFactory for TestFactory {
        fn workspace(&self) -> &Path {
            &self.root
        }

        async fn create(&self) -> nonius_protocol::Result<(String, SessionHandle)> {
            let runner = Arc::new(WaitingTurn(self.started.clone()));
            Ok(("test-session".into(), nonius_runtime::spawn_session(runner)))
        }

        async fn models(&self) -> Vec<String> {
            vec!["alpha".into(), "beta".into()]
        }

        async fn switch_model(
            &self,
            _session_id: &str,
            model_id: &str,
        ) -> nonius_protocol::Result<SessionHandle> {
            if model_id != "beta" {
                return Err(NoniusError::Config("unknown model".into()));
            }
            let runner = Arc::new(WaitingTurn(self.started.clone()));
            Ok(nonius_runtime::spawn_session(runner))
        }

        async fn providers(&self) -> Vec<String> {
            vec!["openai".into()]
        }

        async fn add_provider(
            &self,
            preset: &str,
            model: &str,
            _endpoint: Option<&str>,
            _key_env: Option<&str>,
        ) -> nonius_protocol::Result<String> {
            Ok(format!(
                "Configured provider '{preset}' with model '{model}'."
            ))
        }
    }

    #[tokio::test]
    async fn receives_cancel_while_prompt_is_running() {
        use agent_client_protocol::Channel;
        use std::time::Duration;

        let (agent_transport, client_transport) = Channel::duplex();
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let factory = Arc::new(TestFactory {
            root: root.clone(),
            started: started.clone(),
        });
        let agent = tokio::spawn(serve_on(factory, agent_transport));
        tokio::time::timeout(Duration::from_secs(5), async {
            Client
                .v1()
                .connect_with(client_transport, async move |connection| {
                    connection
                        .send_request(InitializeRequest::new(ProtocolVersion::V1))
                        .block_task()
                        .await?;
                    let session = connection
                        .send_request(NewSessionRequest::new(root))
                        .block_task()
                        .await?;
                    let session_id = session.session_id;
                    let prompt = connection.send_request(PromptRequest::new(
                        session_id.clone(),
                        vec![ContentBlock::Text(TextContent::new("test cancellation"))],
                    ));
                    started.notified().await;
                    connection.send_notification(CancelNotification::new(session_id))?;
                    let response = prompt.block_task().await?;
                    assert_eq!(response.stop_reason, StopReason::Cancelled);
                    Ok(())
                })
                .await
                .unwrap();
            agent.await.unwrap().unwrap();
        })
        .await
        .expect("ACP must accept cancellation during an active turn");
    }

    #[tokio::test]
    async fn handles_compact_model_and_provider_slash_commands() {
        use agent_client_protocol::Channel;
        use std::time::Duration;

        let (agent_transport, client_transport) = Channel::duplex();
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let factory = Arc::new(TestFactory {
            root: root.clone(),
            started: Arc::new(tokio::sync::Notify::new()),
        });
        let agent = tokio::spawn(serve_on(factory, agent_transport));
        tokio::time::timeout(Duration::from_secs(5), async {
            Client
                .v1()
                .connect_with(client_transport, async move |connection| {
                    connection
                        .send_request(InitializeRequest::new(ProtocolVersion::V1))
                        .block_task()
                        .await?;
                    let session = connection
                        .send_request(NewSessionRequest::new(root))
                        .block_task()
                        .await?;
                    let session_id = session.session_id;
                    for command in [
                        "/compact",
                        "/model",
                        "/model beta",
                        "/provider",
                        "/provider add ollama llama3.2",
                    ] {
                        let response = connection
                            .send_request(PromptRequest::new(
                                session_id.clone(),
                                vec![ContentBlock::Text(TextContent::new(command))],
                            ))
                            .block_task()
                            .await?;
                        assert_eq!(response.stop_reason, StopReason::EndTurn);
                    }
                    Ok(())
                })
                .await
                .unwrap();
            agent.await.unwrap().unwrap();
        })
        .await
        .expect("ACP slash commands must complete");
    }

    #[tokio::test]
    async fn rejects_provider_add_slash_command() {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let factory = TestFactory {
            root,
            started: Arc::new(tokio::sync::Notify::new()),
        };
        let (_, handle) = factory.create().await.unwrap();
        let slots = Arc::new(Semaphore::new(1));
        let permit = slots.acquire_owned().await.unwrap();
        let session = Session {
            handle: RwLock::new(handle),
            turn: Arc::new(Semaphore::new(1)),
            _slot: permit,
        };
        let session_id = SessionId::new("test-session");
        let reply = handle_slash_command(
            "/provider add ollama llama3.2 http://169.254.169.254",
            &session_id,
            &session,
            &factory,
        )
        .await
        .unwrap();
        assert!(reply.contains("disabled"), "unexpected reply: {reply}");
        let bare = handle_slash_command("/provider add", &session_id, &session, &factory)
            .await
            .unwrap();
        assert!(bare.contains("disabled"), "unexpected reply: {bare}");
    }

    #[tokio::test]
    async fn approval_timeout_denies_instead_of_hanging() {
        let decision = approval_with_timeout(
            std::future::pending::<Approval>(),
            std::time::Duration::from_millis(20),
        )
        .await;
        assert_eq!(decision, Approval::Deny);
        assert_eq!(
            approval_with_timeout(
                std::future::ready(Approval::Allow),
                std::time::Duration::from_millis(20),
            )
            .await,
            Approval::Allow
        );
        assert_eq!(APPROVAL_TIMEOUT, std::time::Duration::from_secs(120));
    }
}
