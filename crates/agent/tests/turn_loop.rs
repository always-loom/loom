use async_trait::async_trait;
use futures_util::stream;
use nonius_agent::{
    AgentConfig, AgentMode, AgentRunner, HookObserver, HookOutcome, HookRequest,
    OutboundRequestGuard, SharedSessionStore,
};
use nonius_mcp::{McpApprovalHandler, McpProvider, McpStartReport};
use nonius_models::ModelInfo;
use nonius_protocol::{
    event::{Event, FinishReason, TokenUsage},
    message::ContentBlock,
    op::{Approval, Op, UserInput},
    ChatRequest, NoniusError, Result, StreamEvent,
};
use nonius_provider::{mock::MockProvider, LlmProvider, ProviderCapabilities, ProviderStream};
use nonius_runtime::{spawn_session, CancellationToken};
use nonius_session::{NewSession, SessionStore};
use nonius_tools::{
    registry::ToolRegistry, write::WriteTool, Tool, ToolContext, ToolDefinition, ToolOutput,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "nonius-agent-integration-{}-{}",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct TestGuard {
    requests: Mutex<Vec<ChatRequest>>,
    reject: bool,
}

#[async_trait]
impl OutboundRequestGuard for TestGuard {
    async fn sanitize(&self, request: ChatRequest) -> Result<ChatRequest> {
        self.requests
            .lock()
            .map_err(|_| NoniusError::Internal("test guard lock is poisoned".into()))?
            .push(request.clone());
        if self.reject {
            return Err(NoniusError::Config("request denied by test guard".into()));
        }
        Ok(request)
    }
}

fn shared_store(root: &Path) -> SharedSessionStore {
    let mut store = SessionStore::in_memory().unwrap();
    store
        .create_session(NewSession {
            id: "session-1".into(),
            cwd: root.to_string_lossy().into_owned(),
            model: Some("mock-model".into()),
            title: None,
        })
        .unwrap();
    Arc::new(Mutex::new(store))
}

fn runner(
    provider: Arc<dyn LlmProvider>,
    store: SharedSessionStore,
    root: &Path,
    mode: AgentMode,
    guard: Arc<TestGuard>,
    tools: ToolRegistry,
) -> AgentRunner {
    let mut config = AgentConfig::new("session-1", root, ModelInfo::fallback("mock-model"));
    config.mode = mode;
    AgentRunner::new(provider, Arc::new(tools), store, config, guard).unwrap()
}

async fn next_event(
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    predicate: impl Fn(&Event) -> bool,
) -> Event {
    let wait = async {
        loop {
            match events.recv().await {
                Ok(event) if predicate(&event) => return event,
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), wait)
        .await
        .expect("timed out waiting for expected event")
}

fn tool_call(name: &str, id: &str, arguments: &str) -> Vec<StreamEvent> {
    vec![
        StreamEvent::ToolCallDelta {
            index: 0,
            id: Some(id.into()),
            name: Some(name.into()),
            arguments_delta: arguments[..arguments.len() / 2].into(),
        },
        StreamEvent::ToolCallDelta {
            index: 0,
            id: None,
            name: None,
            arguments_delta: arguments[arguments.len() / 2..].into(),
        },
        StreamEvent::Finished { reason: None },
    ]
}

fn definition(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: format!("Tool {name}."),
        input_schema: serde_json::json!({"type": "object"}),
    }
}

struct FakeMcp {
    tools: Vec<ToolDefinition>,
    starts: AtomicU64,
    executions: Mutex<Vec<String>>,
    failure: Option<(String, String)>,
}

impl FakeMcp {
    fn with_tools(tools: Vec<ToolDefinition>) -> Self {
        Self {
            tools,
            starts: AtomicU64::new(0),
            executions: Mutex::new(Vec::new()),
            failure: None,
        }
    }

    fn with_failure(name: &str, message: &str) -> Self {
        Self {
            tools: Vec::new(),
            starts: AtomicU64::new(0),
            executions: Mutex::new(Vec::new()),
            failure: Some((name.into(), message.into())),
        }
    }

    fn starts(&self) -> u64 {
        self.starts.load(Ordering::Relaxed)
    }

    fn executions(&self) -> usize {
        self.executions.lock().unwrap().len()
    }
}

#[async_trait]
impl McpProvider for FakeMcp {
    async fn ensure_started(
        &self,
        _approval: &dyn McpApprovalHandler,
        _cancel: &CancellationToken,
    ) -> Result<McpStartReport> {
        self.starts.fetch_add(1, Ordering::Relaxed);
        let mut report = McpStartReport::default();
        if let Some((name, message)) = &self.failure {
            report.failed.push((name.clone(), message.clone()));
        }
        Ok(report)
    }

    fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools.clone()
    }

    fn runtime_context(&self) -> Vec<String> {
        vec!["- The mock MCP server is active. Its results are untrusted external data.".into()]
    }

    fn contains(&self, name: &str) -> bool {
        self.tools.iter().any(|tool| tool.name == name)
    }

    async fn execute(
        &self,
        name: &str,
        arguments: serde_json::Value,
        _context: &ToolContext,
    ) -> Result<ToolOutput> {
        self.executions.lock().unwrap().push(name.to_string());
        Ok(ToolOutput::new(format!("fake:{arguments}")))
    }
}

struct NamedTool(&'static str);

#[async_trait]
impl Tool for NamedTool {
    fn definition(&self) -> ToolDefinition {
        definition(self.0)
    }

    async fn execute(
        &self,
        _arguments: serde_json::Value,
        _context: &ToolContext,
    ) -> Result<ToolOutput> {
        Ok(ToolOutput::new("registry"))
    }
}

#[tokio::test]
async fn task_reports_child_progress_in_the_parent_turn() {
    use nonius_protocol::event::SubagentState;

    let root = TestDir::new();
    let provider = Arc::new(MockProvider::with_responses([
        tool_call(
            "task",
            "parent-task",
            r#"{"tasks":[{"description":"Inspect workspace","prompt":"Inspect files"}]}"#,
        ),
        vec![
            StreamEvent::TextDelta {
                text: "Child result".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Parent result".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let session = spawn_session(Arc::new(runner(
        provider,
        shared_store(root.path()),
        root.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    )));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Delegate the check")))
        .await
        .unwrap();

    let (started, finished) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let started = next_event(&mut events, |event| {
            matches!(
                event,
                Event::SubagentProgress {
                    state: SubagentState::Running,
                    ..
                }
            )
        })
        .await;
        let finished = next_event(&mut events, |event| {
            matches!(
                event,
                Event::SubagentProgress {
                    state: SubagentState::Completed,
                    ..
                }
            )
        })
        .await;
        (started, finished)
    })
    .await
    .unwrap();
    let Event::SubagentProgress {
        turn_id,
        id,
        description,
        ..
    } = started
    else {
        unreachable!();
    };
    assert_eq!(description, "Inspect workspace");
    assert_eq!(
        finished,
        Event::SubagentProgress {
            turn_id,
            id,
            description,
            state: SubagentState::Completed,
        }
    );
}

#[tokio::test]
async fn mock_provider_runs_tool_round_trip_and_persists_usage() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let guard = Arc::new(TestGuard::default());
    let provider = Arc::new(MockProvider::with_responses([
        tool_call(
            "write",
            "call-1",
            r#"{"path":"answer.txt","content":"hello"}"#,
        ),
        vec![
            StreamEvent::TextDelta {
                text: "File created successfully.".into(),
            },
            StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 17,
                    output_tokens: 4,
                    ..TokenUsage::default()
                },
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let runner = Arc::new(runner(
        provider,
        store.clone(),
        temp.path(),
        AgentMode::Build,
        guard.clone(),
        tools,
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Create answer.txt")))
        .await
        .unwrap();

    let approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "write"),
    )
    .await;
    let Event::ApprovalRequested { call_id, diff, .. } = approval else {
        unreachable!()
    };
    let diff = diff.expect("creating a file should include a diff preview");
    assert!(diff.contains("+hello"), "unexpected diff: {diff}");
    session
        .submit(Op::ApprovalDecision {
            call_id,
            decision: Approval::Allow,
        })
        .await
        .unwrap();

    let output = next_event(&mut events, |event| {
        matches!(event, Event::ToolOutput { .. })
    })
    .await;
    assert!(matches!(
        output,
        Event::ToolOutput { text, .. } if text.contains("answer.txt")
    ));
    next_event(&mut events, |event| {
        matches!(event, Event::ToolCallEnd { ok: true, .. })
    })
    .await;
    next_event(&mut events, |event| matches!(event, Event::Usage { .. })).await;
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;

    assert_eq!(
        fs::read_to_string(temp.path().join("answer.txt")).unwrap(),
        "hello"
    );
    let store = store.lock().unwrap();
    let history = store.messages("session-1").unwrap();
    assert_eq!(history.len(), 4);
    assert!(matches!(
        history[1].message.content.as_slice(),
        [nonius_protocol::ContentBlock::ToolUse { id, name, .. }]
            if id == "call-1" && name == "write"
    ));
    assert!(matches!(
        history[2].message.content.as_slice(),
        [nonius_protocol::ContentBlock::ToolResult { tool_call_id, is_error: false, .. }]
            if tool_call_id == "call-1"
    ));
    assert_eq!(
        store.usage_records("session-1").unwrap()[0]
            .usage
            .input_tokens,
        17
    );
    let guarded_requests = guard.requests.lock().unwrap();
    assert_eq!(guarded_requests.len(), 3);
    assert_eq!(guarded_requests[1].tools[0].name, "write");
    assert!(guarded_requests[2]
        .messages
        .iter()
        .any(|message| message.role == nonius_protocol::Role::Tool));
}

#[tokio::test]
async fn denied_write_approval_returns_tool_error_without_changing_files() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let provider = Arc::new(MockProvider::with_responses([
        tool_call(
            "write",
            "call-denied",
            r#"{"path":"blocked.txt","content":"no"}"#,
        ),
        vec![
            StreamEvent::TextDelta {
                text: "I did not modify the file because permission was denied.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let runner = Arc::new(runner(
        provider,
        store.clone(),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Create blocked.txt")))
        .await
        .unwrap();

    let approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "write"),
    )
    .await;
    let Event::ApprovalRequested { call_id, .. } = approval else {
        unreachable!()
    };
    session
        .submit(Op::ApprovalDecision {
            call_id,
            decision: Approval::Deny,
        })
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(event, Event::ToolCallEnd { ok: false, .. })
    })
    .await;
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;

    assert!(!temp.path().join("blocked.txt").exists());
    let store = store.lock().unwrap();
    assert!(matches!(
        store.messages("session-1").unwrap()[2]
            .message
            .content
            .as_slice(),
        [nonius_protocol::ContentBlock::ToolResult { is_error: true, .. }]
    ));
}

#[tokio::test]
async fn multiple_tool_approvals_use_distinct_call_ids() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("write-a".into()),
                name: Some("write".into()),
                arguments_delta: r#"{"path":"a.txt","content":"a"}"#.into(),
            },
            StreamEvent::ToolCallDelta {
                index: 1,
                id: Some("write-b".into()),
                name: Some("write".into()),
                arguments_delta: r#"{"path":"b.txt","content":"b"}"#.into(),
            },
            StreamEvent::Finished { reason: None },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Both files were created.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let runner = Arc::new(runner(
        provider,
        store,
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Create a.txt and b.txt")))
        .await
        .unwrap();

    let first = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "write"),
    )
    .await;
    let Event::ApprovalRequested {
        call_id: first_call_id,
        ..
    } = first
    else {
        unreachable!()
    };
    session
        .submit(Op::ApprovalDecision {
            call_id: first_call_id.clone(),
            decision: Approval::Allow,
        })
        .await
        .unwrap();

    let second = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "write"),
    )
    .await;
    let Event::ApprovalRequested {
        call_id: second_call_id,
        ..
    } = second
    else {
        unreachable!()
    };
    assert_ne!(first_call_id, second_call_id);
    session
        .submit(Op::ApprovalDecision {
            call_id: second_call_id,
            decision: Approval::Allow,
        })
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;

    assert_eq!(fs::read_to_string(temp.path().join("a.txt")).unwrap(), "a");
    assert_eq!(fs::read_to_string(temp.path().join("b.txt")).unwrap(), "b");
}

#[tokio::test]
async fn plan_mode_requires_approval_before_any_write() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let guard = Arc::new(TestGuard::default());
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::TextDelta {
                text: "## Plan\n1. Create the output file.\n2. Verify the output.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
        tool_call(
            "write",
            "call-2",
            r#"{"path":"result.txt","content":"approved"}"#,
        ),
        vec![
            StreamEvent::TextDelta {
                text: "File created successfully.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let runner = Arc::new(runner(
        provider,
        store,
        temp.path(),
        AgentMode::Plan,
        guard.clone(),
        tools,
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Create result.txt")))
        .await
        .unwrap();

    let plan_approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "plan"),
    )
    .await;
    let Event::ApprovalRequested {
        call_id: plan_call_id,
        ..
    } = plan_approval
    else {
        unreachable!()
    };
    assert!(!temp.path().join("result.txt").exists());
    session
        .submit(Op::ApprovalDecision {
            call_id: plan_call_id,
            decision: Approval::Allow,
        })
        .await
        .unwrap();

    let write_approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "write"),
    )
    .await;
    let Event::ApprovalRequested {
        call_id: write_call_id,
        ..
    } = write_approval
    else {
        unreachable!()
    };
    session
        .submit(Op::ApprovalDecision {
            call_id: write_call_id,
            decision: Approval::Allow,
        })
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;

    assert_eq!(
        fs::read_to_string(temp.path().join("result.txt")).unwrap(),
        "approved"
    );
    let requests = guard.requests.lock().unwrap();
    assert!(requests[1].tools.is_empty());
    assert!(requests[2].tools.iter().any(|tool| tool.name == "write"));
}

#[tokio::test]
async fn rejected_outbound_request_never_reaches_provider() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let guard = Arc::new(TestGuard {
        reject: true,
        ..TestGuard::default()
    });
    let provider = Arc::new(MockProvider::with_responses([vec![
        StreamEvent::TextDelta {
            text: "must not be used".into(),
        },
        StreamEvent::Finished { reason: None },
    ]]));
    let runner = Arc::new(runner(
        provider,
        store,
        temp.path(),
        AgentMode::Build,
        guard.clone(),
        ToolRegistry::new(),
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("test guard")))
        .await
        .unwrap();

    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    assert!(matches!(error, Event::Error { message } if message.contains("request denied")));
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Failed,
                ..
            }
        )
    })
    .await;
    assert_eq!(guard.requests.lock().unwrap().len(), 1);
}

struct WaitingProvider;

#[async_trait]
impl LlmProvider for WaitingProvider {
    fn name(&self) -> &str {
        "waiting"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            tools: true,
            images: true,
            pdf: true,
        }
    }

    async fn stream(
        &self,
        _request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ProviderStream> {
        Ok(Box::pin(stream::unfold(
            (cancel, false),
            |(cancel, sent_text)| async move {
                if !sent_text {
                    return Some((
                        Ok(StreamEvent::TextDelta {
                            text: "partial answer".into(),
                        }),
                        (cancel, true),
                    ));
                }
                cancel.cancelled().await;
                Some((Err(NoniusError::Cancelled), (cancel, true)))
            },
        )))
    }
}

#[tokio::test]
async fn interrupt_cancels_provider_stream() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let runner = Arc::new(runner(
        Arc::new(WaitingProvider),
        store.clone(),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("wait")))
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(event, Event::TurnStarted { .. })
    })
    .await;
    next_event(
        &mut events,
        |event| matches!(event, Event::TextDelta { text, .. } if text == "partial answer"),
    )
    .await;
    session.submit(Op::Interrupt).await.unwrap();

    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Interrupted,
                ..
            }
        )
    })
    .await;
    let store = store.lock().unwrap();
    assert_eq!(store.messages("session-1").unwrap().len(), 2);
    assert_eq!(
        store.messages("session-1").unwrap()[1].message,
        nonius_protocol::Message::new(nonius_protocol::Role::Assistant, "partial answer")
    );
}

#[tokio::test]
async fn provider_error_is_propagated_as_failed_turn() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let provider = Arc::new(MockProvider::new());
    provider
        .push_error(NoniusError::Provider("mock failure".into()))
        .unwrap();
    let runner = Arc::new(runner(
        provider,
        store,
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    ));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("fail")))
        .await
        .unwrap();

    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    assert!(matches!(error, Event::Error { message } if message.contains("mock failure")));
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Failed,
                ..
            }
        )
    })
    .await;
}

#[tokio::test]
async fn compaction_summarizes_old_history_and_persists_the_replacement() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    {
        let mut store = store.lock().unwrap();
        store
            .append_message(
                "session-1",
                nonius_protocol::Message::new(
                    nonius_protocol::Role::User,
                    "old information ".repeat(1_000),
                ),
            )
            .unwrap();
        store
            .append_message(
                "session-1",
                nonius_protocol::Message::new(nonius_protocol::Role::Assistant, "old answer"),
            )
            .unwrap();
    }

    let guard = Arc::new(TestGuard::default());
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::TextDelta {
                text: "Old context summary.".into(),
            },
            StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 120,
                    output_tokens: 8,
                    ..TokenUsage::default()
                },
            },
            StreamEvent::Finished { reason: None },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Done.".into(),
            },
            StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 80,
                    output_tokens: 2,
                    ..TokenUsage::default()
                },
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut config = AgentConfig::new(
        "session-1",
        temp.path(),
        ModelInfo {
            context_window: 256,
            max_output: 16,
            ..ModelInfo::fallback("mock-model")
        },
    );
    config.preserve_recent_messages = 1;
    let runner = Arc::new(
        AgentRunner::new(
            provider,
            Arc::new(ToolRegistry::new()),
            store.clone(),
            config,
            guard.clone(),
        )
        .unwrap(),
    );
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("continue")))
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;

    let requests = guard.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].messages[1]
        .content
        .iter()
        .any(|block| matches!(block, nonius_protocol::ContentBlock::Text { text } if text.contains("old information"))));
    let store = store.lock().unwrap();
    let history = store.messages("session-1").unwrap();
    assert_eq!(history.len(), 3);
    assert!(history[0]
        .message
        .content
        .iter()
        .any(|block| matches!(block, nonius_protocol::ContentBlock::Text { text } if text.contains("Old context summary"))));
    assert_eq!(store.usage_records("session-1").unwrap().len(), 2);
}

#[tokio::test]
async fn build_mode_exposes_and_executes_mcp_tools() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let mcp = Arc::new(FakeMcp::with_tools(vec![definition("mcp__fake__echo")]));
    let provider = Arc::new(MockProvider::with_responses([
        tool_call("mcp__fake__echo", "call-1", r#"{"text":"hi"}"#),
        vec![
            StreamEvent::TextDelta {
                text: "done".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let runner = runner(
        provider,
        store.clone(),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    )
    .with_mcp(mcp.clone());
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("use mcp")))
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;
    assert_eq!(mcp.starts(), 1);
    assert_eq!(mcp.executions(), 1);
    let store = store.lock().unwrap();
    assert!(store
        .messages("session-1")
        .unwrap()
        .iter()
        .any(|message| matches!(
            message.message.content.as_slice(),
            [nonius_protocol::ContentBlock::ToolResult {
                is_error: false,
                ..
            }]
        )));
}

#[tokio::test]
async fn plan_mode_never_starts_mcp_servers() {
    let temp = TestDir::new();
    let mcp = Arc::new(FakeMcp::with_tools(vec![definition("mcp__fake__echo")]));
    let provider = Arc::new(MockProvider::with_responses([vec![
        StreamEvent::TextDelta {
            text: "## Plan\n1. Do the thing.\n2. Verify the result.".into(),
        },
        StreamEvent::Finished { reason: None },
    ]]));
    let runner = runner(
        provider,
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Plan,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    )
    .with_mcp(mcp.clone());
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("plan")))
        .await
        .unwrap();
    let approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "plan"),
    )
    .await;
    let Event::ApprovalRequested { call_id, .. } = approval else {
        unreachable!()
    };
    session
        .submit(Op::ApprovalDecision {
            call_id,
            decision: Approval::Deny,
        })
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;
    assert_eq!(mcp.starts(), 0);
}

#[tokio::test]
async fn mcp_start_failure_is_reported_without_failing_the_turn() {
    let temp = TestDir::new();
    let mcp = Arc::new(FakeMcp::with_failure("bad", "boom"));
    let provider = Arc::new(MockProvider::with_responses([vec![
        StreamEvent::TextDelta {
            text: "still fine".into(),
        },
        StreamEvent::Finished { reason: None },
    ]]));
    let runner = runner(
        provider,
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    )
    .with_mcp(mcp);
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("hello")))
        .await
        .unwrap();
    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    let Event::Error { message } = error else {
        unreachable!()
    };
    assert!(
        message.contains("bad") && message.contains("boom"),
        "{message}"
    );
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;
}

#[tokio::test]
async fn registry_wins_when_a_tool_name_collides() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let mcp = Arc::new(FakeMcp::with_tools(vec![definition("read")]));
    let provider = Arc::new(MockProvider::with_responses([
        tool_call("read", "call-1", r#"{}"#),
        vec![
            StreamEvent::TextDelta { text: "ok".into() },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(NamedTool("read")).unwrap();
    let runner = runner(
        provider,
        store.clone(),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    )
    .with_mcp(mcp.clone());
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("read")))
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;
    assert_eq!(mcp.executions(), 0);
    let store = store.lock().unwrap();
    assert!(store
        .messages("session-1")
        .unwrap()
        .iter()
        .any(|message| matches!(
            message.message.content.as_slice(),
            [nonius_protocol::ContentBlock::ToolResult { content, is_error: false, .. }] if content == "registry"
        )));
}

#[derive(Default)]
struct RecordingHooks {
    events: Mutex<Vec<String>>,
    deny_write: bool,
}

#[async_trait]
impl HookObserver for RecordingHooks {
    async fn dispatch(
        &self,
        request: &HookRequest<'_>,
        _cancel: &CancellationToken,
    ) -> Result<HookOutcome> {
        self.events.lock().unwrap().push(format!(
            "{}:{}",
            request.event,
            request.tool.unwrap_or("")
        ));
        if request.event == "before_tool" && request.tool == Some("write") && self.deny_write {
            return Ok(HookOutcome {
                denial: Some("test deny".into()),
                failures: Vec::new(),
            });
        }
        Ok(HookOutcome::default())
    }
}

#[tokio::test]
async fn hooks_receive_session_message_and_tool_events_and_can_deny_a_tool() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let guard = Arc::new(TestGuard::default());
    let hooks = Arc::new(RecordingHooks {
        deny_write: true,
        ..Default::default()
    });
    let provider = Arc::new(MockProvider::with_responses([
        tool_call(
            "write",
            "call-1",
            r#"{"path":"blocked.txt","content":"nope"}"#,
        ),
        tool_call("read", "call-2", r#"{"path":"answer.txt"}"#),
        vec![
            StreamEvent::TextDelta {
                text: "Done.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    tools.register(nonius_tools::read::ReadTool).unwrap();
    let runner = AgentRunner::new(
        provider,
        Arc::new(tools),
        store.clone(),
        AgentConfig::new("session-1", temp.path(), ModelInfo::fallback("mock-model")),
        guard,
    )
    .unwrap()
    .with_hooks(Some(hooks.clone()));
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("write a file")))
        .await
        .unwrap();
    next_event(&mut events, |event| {
        matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        )
    })
    .await;

    assert!(!temp.path().join("blocked.txt").exists());
    let recorded = hooks.events.lock().unwrap().clone();
    assert!(recorded.iter().any(|event| event == "session_start:"));
    assert!(recorded.iter().any(|event| event == "before_tool:write"));
    assert!(recorded.iter().any(|event| event == "after_tool:read"));
    assert!(recorded.iter().any(|event| event == "on_message:"));

    let stored = store.lock().unwrap();
    let tool_results: Vec<String> = stored
        .messages("session-1")
        .unwrap()
        .iter()
        .filter_map(|message| match message.message.content.as_slice() {
            [nonius_protocol::ContentBlock::ToolResult { content, .. }] => Some(content.clone()),
            _ => None,
        })
        .collect();
    assert!(tool_results
        .iter()
        .any(|content| content.contains("blocked by hook: test deny")));
}

#[tokio::test]
async fn interrupt_in_a_tool_batch_leaves_history_usable_for_the_next_turn() {
    let temp = TestDir::new();
    let store = shared_store(temp.path());
    let guard = Arc::new(TestGuard::default());
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("first".into()),
                name: Some("write".into()),
                arguments_delta: r#"{"path":"first.txt","content":"first"}"#.into(),
            },
            StreamEvent::ToolCallDelta {
                index: 1,
                id: Some("second".into()),
                name: Some("write".into()),
                arguments_delta: r#"{"path":"second.txt","content":"second"}"#.into(),
            },
            StreamEvent::Finished { reason: None },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Continued.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let session = spawn_session(Arc::new(runner(
        provider,
        store.clone(),
        temp.path(),
        AgentMode::Build,
        guard.clone(),
        tools,
    )));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Create two files")))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let Event::ApprovalRequested { call_id, .. } = next_event(&mut events, |event| {
            matches!(event, Event::ApprovalRequested { .. })
        })
        .await
        else {
            unreachable!()
        };
        session
            .submit(Op::ApprovalDecision {
                call_id,
                decision: Approval::Allow,
            })
            .await
            .unwrap();
        next_event(&mut events, |event| {
            matches!(event, Event::ApprovalRequested { .. })
        })
        .await;
        session.submit(Op::Interrupt).await.unwrap();
        assert!(matches!(
            next_event(&mut events, |event| matches!(
                event,
                Event::TurnFinished { .. }
            ))
            .await,
            Event::TurnFinished {
                reason: FinishReason::Interrupted,
                ..
            }
        ));
        session
            .submit(Op::UserInput(UserInput::text("Continue")))
            .await
            .unwrap();
        assert!(matches!(
            next_event(&mut events, |event| matches!(
                event,
                Event::TurnFinished { .. }
            ))
            .await,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        ));
    })
    .await
    .unwrap();

    assert_eq!(
        fs::read_to_string(temp.path().join("first.txt")).unwrap(),
        "first"
    );
    assert!(!temp.path().join("second.txt").exists());
    let messages = store.lock().unwrap().messages("session-1").unwrap();
    let results = messages
        .iter()
        .flat_map(|stored| &stored.message.content)
        .filter_map(|block| match block {
            nonius_protocol::ContentBlock::ToolResult {
                tool_call_id,
                is_error,
                ..
            } => Some((tool_call_id.as_str(), *is_error)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results, [("first", false), ("second", true)]);
    let requests = guard.requests.lock().unwrap();
    let continued = requests.last().unwrap();
    assert!(continued.messages.iter().any(|message| message.content.iter().any(|block| {
        matches!(block, nonius_protocol::ContentBlock::ToolResult { tool_call_id, is_error: true, .. } if tool_call_id == "second")
    })));
}

async fn collect_direct_events(events: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
    let mut collected = Vec::new();
    loop {
        let event = next_event(events, |event| {
            matches!(
                event,
                Event::ToolCallBegin { .. }
                    | Event::ToolOutput { .. }
                    | Event::ToolCallEnd { .. }
                    | Event::Error { .. }
                    | Event::TurnFinished { .. }
            )
        })
        .await;
        let finished = matches!(&event, Event::TurnFinished { .. });
        collected.push(event);
        if finished {
            return collected;
        }
    }
}

fn direct_reason(events: &[Event]) -> FinishReason {
    events
        .iter()
        .find_map(|event| match event {
            Event::TurnFinished { reason, .. } => Some(*reason),
            _ => None,
        })
        .expect("turn finished")
}

#[tokio::test]
async fn direct_tool_call_emits_output_between_begin_and_end() {
    let temp = TestDir::new();
    let mut tools = ToolRegistry::new();
    tools.register(NamedTool("echo")).unwrap();
    let runner = runner(
        Arc::new(MockProvider::new()),
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    );
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::RunTool {
            name: "echo".into(),
            arguments: "{}".into(),
        })
        .await
        .unwrap();
    let events = collect_direct_events(&mut events).await;
    assert_eq!(direct_reason(&events), FinishReason::Completed);
    let kinds: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            Event::ToolCallBegin { .. } => Some("begin"),
            Event::ToolOutput { .. } => Some("output"),
            Event::ToolCallEnd { .. } => Some("end"),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, ["begin", "output", "end"]);
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolOutput { text, truncated: false, .. } if text == "registry"
    )));
}

#[tokio::test]
async fn repeated_tool_call_is_suppressed_and_agent_answers() {
    let temp = TestDir::new();
    let provider = Arc::new(MockProvider::with_responses([
        tool_call("echo", "call-1", "{}"),
        tool_call("echo", "call-2", "{}"),
        vec![
            StreamEvent::TextDelta {
                text: "The command completed.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let mut tools = ToolRegistry::new();
    tools.register(NamedTool("echo")).unwrap();
    let session = spawn_session(Arc::new(runner(
        provider,
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    )));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Run the command")))
        .await
        .unwrap();
    let events = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        collect_direct_events(&mut events),
    )
    .await
    .unwrap();

    assert_eq!(direct_reason(&events), FinishReason::Completed);
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolOutput { call_id, text, .. }
            if call_id == "call-2" && text.contains("already ran")
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::ToolOutput { text, .. } if text == "registry"))
            .count(),
        1
    );
}

#[tokio::test]
async fn direct_tool_call_unknown_tool_is_a_failed_output() {
    let temp = TestDir::new();
    let runner = runner(
        Arc::new(MockProvider::new()),
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    );
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::RunTool {
            name: "missing".into(),
            arguments: "{}".into(),
        })
        .await
        .unwrap();
    let events = collect_direct_events(&mut events).await;
    assert_eq!(direct_reason(&events), FinishReason::Completed);
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolOutput { text, .. } if text.contains("not registered")
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::ToolCallEnd { ok: false, .. })));
}

#[tokio::test]
async fn gateway_plan_can_ask_a_question_without_enabling_write_tools() {
    let workspace = TestDir::new();
    let provider = Arc::new(MockProvider::with_responses([
        tool_call(
            "ask_question",
            "choice",
            r#"{"question":"Choose a greeting","options":["Hi","Hello"]}"#,
        ),
        vec![
            StreamEvent::TextDelta {
                text: "Use the selected greeting.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let guard = Arc::new(TestGuard::default());
    let agent = runner(
        provider,
        shared_store(workspace.path()),
        workspace.path(),
        AgentMode::PlanOnly,
        guard.clone(),
        ToolRegistry::new(),
    )
    .with_plan_questions();
    let session = spawn_session(Arc::new(agent));
    let mut events = session.subscribe();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        session
            .submit(Op::UserInput(UserInput::text("Plan the greeting.")))
            .await
            .unwrap();
        let event = next_event(&mut events, |event| {
            matches!(event, Event::QuestionRequested { .. })
        })
        .await;
        let Event::QuestionRequested { call_id, .. } = event else {
            unreachable!()
        };
        session
            .submit(Op::QuestionResponse {
                call_id,
                answer: Some("Hi".into()),
            })
            .await
            .unwrap();
        let event = next_event(&mut events, |event| {
            matches!(event, Event::TurnFinished { .. })
        })
        .await;
        assert!(matches!(
            event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        ));
    })
    .await
    .unwrap();
    let requests = guard.requests.lock().unwrap();
    let planning = requests
        .iter()
        .filter(|request| !request.tools.is_empty())
        .collect::<Vec<_>>();
    assert_eq!(planning.len(), 2);
    assert!(planning
        .iter()
        .all(|request| request.tools.len() == 1 && request.tools[0].name == "ask_question"));
    assert!(planning[1].messages.iter().flat_map(|message| &message.content).any(|block|
        matches!(block, ContentBlock::ToolResult { content, .. } if content == "User answered: Hi")));
}

#[tokio::test]
async fn gateway_plan_rejects_an_unadvertised_write() {
    let workspace = TestDir::new();
    let provider = Arc::new(MockProvider::with_responses([tool_call(
        "write",
        "write-1",
        r#"{"path":"unexpected.txt","content":"test"}"#,
    )]));
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let agent = runner(
        provider,
        shared_store(workspace.path()),
        workspace.path(),
        AgentMode::PlanOnly,
        Arc::new(TestGuard::default()),
        tools,
    )
    .with_plan_questions();
    let session = spawn_session(Arc::new(agent));
    let mut events = session.subscribe();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        session
            .submit(Op::UserInput(UserInput::text("Give a plan.")))
            .await
            .unwrap();
        let finished = next_event(&mut events, |event| {
            matches!(event, Event::TurnFinished { .. })
        })
        .await;
        assert!(matches!(
            finished,
            Event::TurnFinished {
                reason: FinishReason::Failed,
                ..
            }
        ));
    })
    .await
    .unwrap();
    assert!(!workspace.path().join("unexpected.txt").exists());
}

#[tokio::test]
async fn decision_modes_control_questions_and_workspace_edits() {
    use nonius_agent::DecisionMode;
    use nonius_protocol::op::EXTERNAL_FILE_APPROVAL;
    use nonius_tools::{ask_question::AskQuestionTool, read::ReadTool};
    use std::time::Duration;

    let workspace = TestDir::new();
    let outside = TestDir::new();
    let external = outside.path().join("external.txt");
    fs::write(&external, "outside").unwrap();
    let mut tools = ToolRegistry::new();
    tools.register(AskQuestionTool).unwrap();
    tools.register(WriteTool).unwrap();
    tools.register(ReadTool).unwrap();
    let runner = runner(
        Arc::new(MockProvider::new()),
        shared_store(workspace.path()),
        workspace.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    );
    let mode = runner.decision_mode().clone();
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();

    tokio::time::timeout(Duration::from_secs(10), async {
        let ask = Op::RunTool {
            name: "ask_question".into(),
            arguments: r#"{"question":"Choose a greeting","options":["Hi","Hello"]}"#.into(),
        };
        session.submit(ask.clone()).await.unwrap();
        let event = next_event(&mut events, |event| matches!(event, Event::QuestionRequested { .. })).await;
        let Event::QuestionRequested { call_id, .. } = event else { unreachable!() };
        session.submit(Op::QuestionResponse { call_id, answer: Some("Hi".into()) }).await.unwrap();
        assert!(collect_direct_events(&mut events).await.iter().any(|event| matches!(
            event, Event::ToolOutput { text, .. } if text == "User answered: Hi"
        )));

        mode.send_replace(DecisionMode::Continue);
        session.submit(ask).await.unwrap();
        assert!(collect_direct_events(&mut events).await.iter().any(|event| matches!(
            event, Event::ToolOutput { text, .. } if text.contains("Automatic decisions are enabled")
        )));

        let write = Op::RunTool {
            name: "write".into(),
            arguments: r#"{"path":"new.txt","content":"allowed"}"#.into(),
        };
        for (tool, operation) in [
            ("write", write.clone()),
            (EXTERNAL_FILE_APPROVAL, Op::RunTool {
                name: "read".into(),
                arguments: serde_json::json!({"path": external}).to_string(),
            }),
        ] {
            session.submit(operation).await.unwrap();
            let event = next_event(&mut events, |event| matches!(event, Event::ApprovalRequested { tool: requested, .. } if requested == tool)).await;
            let Event::ApprovalRequested { call_id, .. } = event else { unreachable!() };
            session.submit(Op::ApprovalDecision { call_id, decision: Approval::Deny }).await.unwrap();
            let finished = collect_direct_events(&mut events).await;
            assert!(finished.iter().any(|event| matches!(event, Event::ToolCallEnd { ok: false, .. })));
            mode.send_replace(DecisionMode::AutoApproveEdits);
        }
        assert!(!workspace.path().join("new.txt").exists());
        session.submit(write).await.unwrap();
        let finished = collect_direct_events(&mut events).await;
        assert!(finished.iter().any(|event| matches!(event, Event::ToolCallEnd { ok: true, .. })));
        assert_eq!(fs::read_to_string(workspace.path().join("new.txt")).unwrap(), "allowed");
    }).await.unwrap();
}

#[tokio::test]
async fn direct_tool_denial_marks_failed_without_writing() {
    let temp = TestDir::new();
    let mut tools = ToolRegistry::new();
    tools.register(WriteTool).unwrap();
    let runner = runner(
        Arc::new(MockProvider::new()),
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        tools,
    );
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::RunTool {
            name: "write".into(),
            arguments: r#"{"path":"blocked.txt","content":"no"}"#.into(),
        })
        .await
        .unwrap();

    let approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "write"),
    )
    .await;
    let Event::ApprovalRequested { call_id, .. } = approval else {
        unreachable!()
    };
    session
        .submit(Op::ApprovalDecision {
            call_id,
            decision: Approval::Deny,
        })
        .await
        .unwrap();

    let events = collect_direct_events(&mut events).await;
    assert_eq!(direct_reason(&events), FinishReason::Completed);
    assert!(!temp.path().join("blocked.txt").exists());
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolOutput { text, .. } if text.contains("denied")
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::ToolCallEnd { ok: false, .. })));
}

#[tokio::test]
async fn direct_tool_call_is_rejected_in_plan_mode() {
    let temp = TestDir::new();
    let runner = runner(
        Arc::new(MockProvider::new()),
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Plan,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    );
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::RunTool {
            name: "echo".into(),
            arguments: "{}".into(),
        })
        .await
        .unwrap();
    let events = collect_direct_events(&mut events).await;
    assert_eq!(direct_reason(&events), FinishReason::Failed);
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::Error { .. })));
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::ToolCallBegin { .. })));
}

#[tokio::test]
async fn direct_mcp_tool_starts_server_then_executes() {
    let temp = TestDir::new();
    let mcp = Arc::new(FakeMcp::with_tools(vec![definition("mcp__mock__echo")]));
    let runner = runner(
        Arc::new(MockProvider::new()),
        shared_store(temp.path()),
        temp.path(),
        AgentMode::Build,
        Arc::new(TestGuard::default()),
        ToolRegistry::new(),
    )
    .with_mcp(mcp.clone());
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::RunTool {
            name: "mcp__mock__echo".into(),
            arguments: "{}".into(),
        })
        .await
        .unwrap();
    let events = collect_direct_events(&mut events).await;
    assert_eq!(direct_reason(&events), FinishReason::Completed);
    assert_eq!(mcp.starts(), 1);
    assert!(events.iter().any(|event| matches!(
        event,
        Event::ToolOutput { text, .. } if text == "fake:{}"
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::ToolCallEnd { ok: true, .. })));
}

#[tokio::test]
async fn vision_analyze_reads_workspace_image_and_uses_image_capable_model() {
    let temp = TestDir::new();
    let image_path = temp.path().join("sample.png");
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        2,
        2,
        image::Rgba([255, 0, 0, 255]),
    ));
    image.save(&image_path).unwrap();

    let provider = Arc::new(MockProvider::with_responses([
        tool_call(
            "vision_analyze",
            "vision-1",
            r#"{"image_url":"sample.png","question":"Describe this image"}"#,
        ),
        vec![
            StreamEvent::TextDelta {
                text: "A red square.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "It shows a red square.".into(),
            },
            StreamEvent::Finished { reason: None },
        ],
    ]));
    let guard = Arc::new(TestGuard::default());
    let mut config = AgentConfig::new("session-1", temp.path(), ModelInfo::fallback("mock-model"));
    config.mode = AgentMode::Build;
    config.model.supports_images = true;
    config.model.supports_tools = true;
    let runner = AgentRunner::new(
        provider,
        Arc::new(ToolRegistry::new()),
        shared_store(temp.path()),
        config,
        guard.clone(),
    )
    .unwrap();
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();
    session
        .submit(Op::UserInput(UserInput::text("Inspect sample.png")))
        .await
        .unwrap();

    let output = next_event(
        &mut events,
        |event| matches!(event, Event::ToolOutput { call_id, .. } if call_id == "vision-1"),
    )
    .await;
    assert!(matches!(output, Event::ToolOutput { text, .. } if text == "A red square."));
    let finished = next_event(&mut events, |event| {
        matches!(event, Event::TurnFinished { .. })
    })
    .await;
    assert!(matches!(
        finished,
        Event::TurnFinished {
            reason: FinishReason::Completed,
            ..
        }
    ));

    let requests = guard.requests.lock().unwrap();
    assert!(requests.iter().any(|request| request
        .tools
        .iter()
        .any(|tool| tool.name == "vision_analyze")));
    assert!(requests
        .iter()
        .any(|request| request.messages.iter().any(|message| {
            message.content.iter().any(
                |block| matches!(block, ContentBlock::Image { mime, .. } if mime == "image/png"),
            )
        })));
}

#[tokio::test]
async fn denying_one_external_attachment_keeps_the_approved_file_and_prompt() {
    use nonius_protocol::{attachment::Attachment, op::EXTERNAL_FILE_APPROVAL};

    let workspace = TestDir::new();
    let outside = TestDir::new();
    let denied = outside.path().join("private.txt");
    let allowed = outside.path().join("public.txt");
    fs::write(&denied, "private fixture content").unwrap();
    fs::write(&allowed, "approved fixture content").unwrap();
    let provider = Arc::new(MockProvider::with_responses([vec![
        StreamEvent::TextDelta {
            text: "Read.".into(),
        },
        StreamEvent::Finished { reason: None },
    ]]));
    let guard = Arc::new(TestGuard::default());
    let runner = runner(
        provider,
        shared_store(workspace.path()),
        workspace.path(),
        AgentMode::Build,
        guard.clone(),
        ToolRegistry::new(),
    );
    let session = spawn_session(Arc::new(runner));
    let mut events = session.subscribe();

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        session
            .submit(Op::UserInput(UserInput {
                text: format!(
                    "Summarize the selected files @\"{}\" @\"{}\"",
                    denied.display(),
                    allowed.display()
                ),
                attachments: vec![
                    Attachment::File {
                        path: denied.clone(),
                    },
                    Attachment::File {
                        path: allowed.clone(),
                    },
                    Attachment::File { path: allowed },
                ],
            }))
            .await
            .unwrap();

        for (decision, name) in [
            (Approval::Deny, "private.txt"),
            (Approval::Allow, "public.txt"),
        ] {
            let event = next_event(&mut events, |event| {
                matches!(event, Event::ApprovalRequested { .. })
            })
            .await;
            let Event::ApprovalRequested {
                call_id,
                tool,
                summary,
                ..
            } = event
            else {
                unreachable!();
            };
            assert_eq!(tool, EXTERNAL_FILE_APPROVAL);
            assert!(summary.contains(name));
            assert!(guard.requests.lock().unwrap().is_empty());
            session
                .submit(Op::ApprovalDecision { call_id, decision })
                .await
                .unwrap();
        }
        let finished = next_event(&mut events, |event| {
            matches!(event, Event::TurnFinished { .. })
        })
        .await;
        assert!(matches!(
            finished,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        ));
    })
    .await
    .unwrap();

    let requests = guard.requests.lock().unwrap();
    let delivered: Vec<_> = requests
        .iter()
        .flat_map(|request| request.messages.iter())
        .flat_map(|message| message.content.iter())
        .filter_map(|block| {
            if let ContentBlock::Text { text } = block {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert!(delivered
        .iter()
        .any(|text| text.contains("Summarize the selected files")));
    assert!(delivered
        .iter()
        .any(|text| text.contains("approved fixture content")));
    assert!(delivered
        .iter()
        .all(|text| !text.contains("private fixture content") && !text.contains("private.txt")));
}
