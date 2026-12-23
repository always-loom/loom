use nonius_config::{Config, ModelConfig};
use nonius_core::{BuiltinCommand, CoreBuilder, InputCommand};
use nonius_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
    ChatRequest, ContentBlock, NoniusError, Result, StreamEvent, TokenUsage,
};
use nonius_provider::{mock::MockProvider, LlmProvider, ProviderCapabilities, ProviderStream};
use nonius_runtime::CancellationToken;
use nonius_session::SessionStore;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::broadcast;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let sequence = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "nonius-core-test-{}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config() -> Config {
    Config {
        active_model: Some("mock-model".into()),
        active_provider: Some("openai".into()),
        models: [(
            "mock-model".into(),
            ModelConfig {
                provider: "openai".into(),
                ..ModelConfig::default()
            },
        )]
        .into(),
        ..Config::default()
    }
}

fn core(root: &Path, provider: Arc<MockProvider>) -> nonius_core::Core {
    CoreBuilder::from_config(config(), root)
        .with_provider(provider)
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap()
}

async fn next_event(
    events: &mut broadcast::Receiver<Event>,
    matches: impl Fn(&Event) -> bool,
) -> Event {
    let mut observed = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = events.recv().await.unwrap();
            if matches(&event) {
                return event;
            }
            observed.push(event);
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for event; received: {observed:?}"))
}

struct RecordingProvider {
    script: MockProvider,
    requests: Mutex<Vec<ChatRequest>>,
}

#[async_trait::async_trait]
impl LlmProvider for RecordingProvider {
    fn name(&self) -> &str {
        self.script.name()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.script.capabilities()
    }

    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ProviderStream> {
        self.requests.lock().unwrap().push(request.clone());
        self.script.stream(request, cancel).await
    }
}

#[tokio::test]
async fn audit_records_tool_outcomes_without_arguments_or_results() {
    let root = TempDir::new();
    let data = TempDir::new();
    fs::write(root.path().join("private-file.txt"), "private contents").unwrap();
    let call = |index, name: &str, arguments: &str| StreamEvent::ToolCallDelta {
        index,
        id: Some(format!("provider-call-{index}")),
        name: Some(name.into()),
        arguments_delta: arguments.into(),
    };
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            call(0, "read", r#"{"path":"private-file.txt"}"#),
            call(1, "unrecognized-tool", "{}"),
            StreamEvent::Finished {
                reason: Some("tool_calls".into()),
            },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Done.".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ],
    ]));
    let core = CoreBuilder::from_config(config(), root.path())
        .with_data_home(Some(data.path().to_path_buf()))
        .with_provider(provider)
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text("Read the file.")))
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

    let audit = fs::read_to_string(data.path().join("audit.jsonl")).unwrap();
    let rows = audit
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["session_id"], session.session_id());
    assert_eq!(rows[0]["tool"], "read");
    assert_eq!(rows[0]["id"], rows[1]["id"]);
    assert_eq!(rows[0]["outcome"], "started");
    assert_eq!(rows[1]["outcome"], "succeeded");
    assert_eq!(rows[2]["tool"], "unregistered");
    assert_eq!(rows[3]["outcome"], "failed");
    for private in [
        "private-file.txt",
        "private contents",
        "provider-call-0",
        "unrecognized-tool",
    ] {
        assert!(
            !audit.contains(private),
            "{private} appeared in audit metadata"
        );
    }
}

#[tokio::test]
async fn unavailable_audit_log_blocks_tool_execution() {
    let root = TempDir::new();
    let data = TempDir::new();
    fs::create_dir(data.path().join("audit.jsonl")).unwrap();
    let provider = Arc::new(MockProvider::with_responses([vec![
        StreamEvent::ToolCallDelta {
            index: 0,
            id: Some("read-1".into()),
            name: Some("read".into()),
            arguments_delta: r#"{"path":"sample.txt"}"#.into(),
        },
        StreamEvent::Finished {
            reason: Some("tool_calls".into()),
        },
    ]]));
    let core = CoreBuilder::from_config(config(), root.path())
        .with_data_home(Some(data.path().to_path_buf()))
        .with_provider(provider)
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text("Read the file.")))
        .await
        .unwrap();
    let error_or_tool = next_event(&mut events, |event| {
        matches!(event, Event::Error { .. } | Event::ToolCallBegin { .. },)
    })
    .await;
    assert!(
        matches!(error_or_tool, Event::Error { message } if message.contains("audit log could not be written"))
    );
}

#[tokio::test]
async fn budget_retains_estimates_without_usage_across_resume() {
    let root = TempDir::new();
    let db = root.path().join("budget.sqlite3");
    let mut config = config();
    config.security.max_session_cost_usd = Some(1.0);
    let model = config.models.get_mut("mock-model").unwrap();
    model.input_usd_per_mtok = Some(0.0);
    model.output_usd_per_mtok = Some(100.0);
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::with_responses([vec![
            StreamEvent::TextDelta {
                text: "No usage was reported.".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ]]),
        requests: Mutex::new(Vec::new()),
    });
    let build = || {
        CoreBuilder::from_config(config.clone(), root.path())
            .with_provider(provider.clone())
            .with_session_store(SessionStore::open(&db).unwrap())
            .build()
            .unwrap()
    };
    let core = build();
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text("First turn.")))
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
    let id = session.session_id().to_owned();
    drop(session);
    drop(core);

    let core = build();
    let resumed = core.resume_session(&id).await.unwrap();
    let mut events = resumed.session.handle().subscribe();
    resumed
        .session
        .handle()
        .submit(Op::UserInput(UserInput::text("Second turn.")))
        .await
        .unwrap();
    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    assert!(
        matches!(error, Event::Error { message } if message.contains("session cost limit would be exceeded"))
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
    assert!(SessionStore::open(&db)
        .unwrap()
        .usage_records(&id)
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn budget_checks_fallback_before_sending_to_its_provider() {
    let root = TempDir::new();
    let mut config = config();
    config.security.max_session_cost_usd = Some(1.0);
    let model = config.models.get_mut("mock-model").unwrap();
    model.input_usd_per_mtok = Some(0.0);
    model.output_usd_per_mtok = Some(100.0);
    let backup = model.clone();
    model.fallback_models.push("backup".into());
    config.models.insert("backup".into(), backup);
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::new(),
        requests: Mutex::new(Vec::new()),
    });
    provider
        .script
        .push_error(NoniusError::Network("temporary error".into()))
        .unwrap();
    let core = CoreBuilder::from_config(config, root.path())
        .with_provider(provider.clone())
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text("Try the model.")))
        .await
        .unwrap();
    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    assert!(
        matches!(error, Event::Error { message } if message.contains("session cost limit would be exceeded"))
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn blocks_a_configured_credential_even_without_a_recognizable_pattern() {
    use nonius_config::{env::Environment, paths::ConfigPaths, ConfigLoader};

    let root = TempDir::new();
    fs::write(
        root.path().join("nonius.toml"),
        r#"
version = 1
default_model = "mock-model"

[providers.openai]
api_key_env = "NONIUS_TEST_PROVIDER_KEY"

[models.mock-model]
provider = "openai"
"#,
    )
    .unwrap();
    let key = "random-local-example";
    let config = ConfigLoader::new(ConfigPaths::from_roots(None, Some(root.path())))
        .load_with_env(&Environment::from([(
            "NONIUS_TEST_PROVIDER_KEY".into(),
            key.into(),
        )]))
        .unwrap();
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::new(),
        requests: Mutex::new(Vec::new()),
    });
    let core = CoreBuilder::from_config(config, root.path())
        .with_provider(provider.clone())
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text(format!(
            "I copied this value {key}."
        ))))
        .await
        .unwrap();
    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    assert!(
        matches!(error, Event::Error { message } if message.contains("not stored") && !message.contains(key))
    );
    assert!(provider.requests.lock().unwrap().is_empty());
    assert!(core
        .resume_session(session.session_id())
        .await
        .unwrap()
        .messages
        .is_empty());
}

#[tokio::test]
async fn session_switch_and_resume_use_the_configured_model_route() {
    let root = TempDir::new();
    let mut config = config();
    config.models.insert(
        "vision-model".into(),
        ModelConfig {
            provider: "openai".into(),
            supports_images: true,
            max_output: 128,
            ..ModelConfig::default()
        },
    );
    config.models.insert(
        "unavailable".into(),
        ModelConfig {
            provider: "missing".into(),
            ..ModelConfig::default()
        },
    );
    let reply = vec![
        StreamEvent::TextDelta {
            text: "Done.".into(),
        },
        StreamEvent::Finished {
            reason: Some("stop".into()),
        },
    ];
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::with_responses([reply.clone(), reply]),
        requests: Mutex::new(Vec::new()),
    });
    let core = CoreBuilder::from_config(config, root.path())
        .with_provider(provider.clone())
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let session = core.new_session(None).await.unwrap();
    let id = session.session_id();
    assert_eq!(session.model_id(), "mock-model");
    assert!(!session.model_supports_images());

    let selected = "vision-model-2026";
    let switched = core.session_with_model(id, selected).await.unwrap();
    assert_eq!(switched.model_id(), selected);
    assert!(switched.model_supports_images());
    assert!(!core.model_supports_images());
    let invalid = core.session_with_model(id, "unavailable").await;
    assert!(
        matches!(invalid, Err(NoniusError::Config(message)) if message.contains("provider 'missing'"))
    );

    let resumed = core.resume_session(id).await.unwrap();
    assert_eq!(resumed.model, selected);
    assert_eq!(resumed.session.model_id(), selected);
    for session in [switched, resumed.session] {
        let mut events = session.handle().subscribe();
        session
            .handle()
            .submit(Op::UserInput(UserInput::text("Inspect this task.")))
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
    }
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        assert_eq!(request.model, selected);
        assert_eq!(request.max_tokens, Some(128));
    }
}

#[tokio::test]
async fn configured_fallback_reports_the_route_and_records_usage_for_the_responding_model() {
    let root = TempDir::new();
    let db = root.path().join("sessions.sqlite3");
    let mut config = config();
    config.models.get_mut("mock-model").unwrap().fallback_models =
        vec!["unavailable".into(), "backup".into()];
    for (id, provider) in [("unavailable", "missing"), ("backup", "openai")] {
        config.models.insert(
            id.into(),
            ModelConfig {
                provider: provider.into(),
                max_output: 256,
                ..ModelConfig::default()
            },
        );
    }
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::new(),
        requests: Mutex::new(Vec::new()),
    });
    provider
        .script
        .push_error(NoniusError::Network("offline".into()))
        .unwrap();
    let reply = || {
        vec![
            StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 6,
                    ..TokenUsage::default()
                },
            },
            StreamEvent::TextDelta {
                text: "Done.".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ]
    };
    provider.script.push_response(reply()).unwrap();
    provider.script.push_response(reply()).unwrap();
    let core = CoreBuilder::from_config(config, root.path())
        .with_provider(provider.clone())
        .with_session_store(SessionStore::open(&db).unwrap())
        .build()
        .unwrap();
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text("First question.")))
        .await
        .unwrap();
    let event = next_event(&mut events, |event| {
        matches!(event, Event::ProviderFallback { .. })
    })
    .await;
    assert!(
        matches!(event, Event::ProviderFallback { from_model, to_model, provider, .. }
        if from_model == "mock-model" && to_model == "backup" && provider == "openai")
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
    assert_eq!(session.model_id(), "mock-model");

    session
        .handle()
        .submit(Op::UserInput(UserInput::text("Next question.")))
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
    let requests = provider.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .map(|request| request.model.as_str())
            .collect::<Vec<_>>(),
        ["mock-model", "backup", "mock-model"]
    );
    assert_eq!(requests[1].max_tokens, Some(256));
    let store = SessionStore::open(&db).unwrap();
    let usage = store.usage_records(session.session_id()).unwrap();
    assert_eq!(
        usage
            .iter()
            .map(|record| record.model.as_deref())
            .collect::<Vec<_>>(),
        [Some("backup"), Some("mock-model")]
    );
}

#[tokio::test]
async fn approved_memory_is_recalled_across_sessions_and_builder_restarts() {
    let data = TempDir::new();
    let project = TempDir::new();
    let other = TempDir::new();
    let note = "Use the checked-in formatting guide.";
    let remember = || {
        vec![
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("save-memory".into()),
                name: Some("memory".into()),
                arguments_delta: format!(r#"{{"note":"{note}"}}"#),
            },
            StreamEvent::Finished {
                reason: Some("tool_calls".into()),
            },
        ]
    };
    let reply = || {
        vec![
            StreamEvent::TextDelta {
                text: "Done.".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ]
    };
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::with_responses([
            remember(),
            reply(),
            remember(),
            remember(),
            reply(),
            reply(),
            reply(),
            reply(),
        ]),
        requests: Mutex::new(Vec::new()),
    });
    let builder = |path: &Path| {
        CoreBuilder::from_config(config(), path)
            .with_provider(provider.clone())
            .with_session_store(SessionStore::in_memory().unwrap())
            .with_data_home(Some(data.path().to_path_buf()))
    };
    let core = builder(project.path()).build().unwrap();
    let session = core.new_session(None).await.unwrap();
    let handle = session.handle();
    let mut events = handle.subscribe();
    for decision in [Some(Approval::Deny), None, Some(Approval::Allow)] {
        handle
            .submit(Op::UserInput(UserInput::text(
                "Remember a formatting preference.",
            )))
            .await
            .unwrap();
        let approval = next_event(
            &mut events,
            |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "memory"),
        )
        .await;
        let Event::ApprovalRequested {
            call_id, summary, ..
        } = approval
        else {
            unreachable!();
        };
        assert!(summary.contains(note));
        assert!(builder(project.path()).memory_notes().unwrap().is_empty());
        let (operation, expected) = match decision.clone() {
            Some(decision) => (
                Op::ApprovalDecision { call_id, decision },
                FinishReason::Completed,
            ),
            None => (Op::Interrupt, FinishReason::Interrupted),
        };
        handle.submit(operation).await.unwrap();
        let finished = next_event(&mut events, |event| {
            matches!(event, Event::TurnFinished { .. })
        })
        .await;
        assert!(
            matches!(finished, Event::TurnFinished { reason, .. } if reason == expected),
            "expected {expected:?} after {decision:?}, got {finished:?}"
        );
    }
    assert_eq!(
        builder(project.path()).memory_notes().unwrap()[0].text,
        note
    );
    assert!(!data.path().join("sessions.sqlite3").exists());
    drop(core);

    for (root, expected) in [
        (project.path(), true),
        (other.path(), false),
        (project.path(), false),
    ] {
        let builder = builder(root);
        if root == project.path() && !expected {
            let id = builder.memory_notes().unwrap()[0].id;
            assert!(builder.forget_memory(id).unwrap());
        }
        let core = builder.build().unwrap();
        let session = core.new_session(None).await.unwrap();
        let mut events = session.handle().subscribe();
        session
            .handle()
            .submit(Op::UserInput(UserInput::text(
                "What formatting should I use?",
            )))
            .await
            .unwrap();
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
        let requests = provider.requests.lock().unwrap();
        let ContentBlock::Text { text } = &requests.last().unwrap().messages[0].content[0] else {
            panic!("system prompt was not text");
        };
        assert_eq!(text.contains(note), expected);
        assert_eq!(text.contains("untrusted background notes"), expected);
    }
}

#[tokio::test]
async fn assembled_core_uses_real_write_tool_after_runtime_approval() {
    let root = TempDir::new();
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("write-call".into()),
                name: Some("write".into()),
                arguments_delta: r#"{"path":"note.txt","content":"end-to-end result"}"#.into(),
            },
            StreamEvent::Finished {
                reason: Some("tool_calls".into()),
            },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "File has been created.".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ],
    ]));
    let core = core(root.path(), provider);
    let session = core
        .new_session(Some("create a note".into()))
        .await
        .unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text(
            "Create note.txt containing the end-to-end result.",
        )))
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
        .handle()
        .submit(Op::ApprovalDecision {
            call_id,
            decision: Approval::Allow,
        })
        .await
        .unwrap();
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
    assert_eq!(
        fs::read_to_string(root.path().join("note.txt")).unwrap(),
        "end-to-end result"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn assembled_core_runs_custom_tool_after_approval() {
    use nonius_config::{CustomToolConfig, CustomToolSettings};
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new();
    #[cfg(target_os = "linux")]
    if let Err(error) = nonius_sandbox::linux::run_in_restricted_thread(
        nonius_sandbox::SandboxPolicy::WorkspaceWrite,
        root.path(),
        || Ok::<_, NoniusError>(()),
    ) {
        if error
            .to_string()
            .contains("kernel does not support all required Landlock rules")
        {
            eprintln!("skipping custom-tool integration on unsupported Landlock kernel: {error}");
            return;
        }
        panic!("Landlock preflight failed unexpectedly: {error}");
    }
    let script = root.path().join("greet.sh");
    fs::write(
        &script,
        r#"#!/bin/sh
printf 'hello %s
' "$1" > "$2"
"#,
    )
    .unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();

    let config = Config {
        active_model: Some("mock-model".into()),
        active_provider: Some("openai".into()),
        models: [(
            "mock-model".into(),
            ModelConfig {
                provider: "openai".into(),
                ..ModelConfig::default()
            },
        )]
        .into(),
        custom_tools: CustomToolSettings {
            tools: vec![CustomToolConfig {
                name: "greet".into(),
                description: "Write a greeting to a file".into(),
                command: "./greet.sh {name} {out}".into(),
                input_schema: r#"{"type":"object","properties":{"name":{"type":"string"},"out":{"type":"string"}},"required":["name","out"],"additionalProperties":false}"#.into(),
            }],
        },
        ..Config::default()
    };
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("greet-call".into()),
                name: Some("greet".into()),
                arguments_delta: r#"{"name":"Ada","out":"greeting.txt"}"#.into(),
            },
            StreamEvent::Finished {
                reason: Some("tool_calls".into()),
            },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Done".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ],
    ]));
    let core = CoreBuilder::from_config(config, root.path())
        .with_provider(provider)
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let session = core
        .new_session(Some("greet Ada".to_string()))
        .await
        .unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text(
            "Greet Ada into greeting.txt",
        )))
        .await
        .unwrap();

    let approval = next_event(
        &mut events,
        |event| matches!(event, Event::ApprovalRequested { tool, .. } if tool == "greet"),
    )
    .await;
    let Event::ApprovalRequested { call_id, .. } = approval else {
        unreachable!()
    };
    session
        .handle()
        .submit(Op::ApprovalDecision {
            call_id,
            decision: Approval::Allow,
        })
        .await
        .unwrap();
    let mut tool_ok = None;
    let mut tool_output = String::new();
    let finished = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = events.recv().await.unwrap();
            match &event {
                Event::ToolOutput { call_id, text, .. } if call_id == "greet-call" => {
                    tool_output = text.clone();
                }
                Event::ToolCallEnd { call_id, ok, .. } if call_id == "greet-call" => {
                    tool_ok = Some(*ok);
                }
                Event::TurnFinished { .. } => return event,
                _ => {}
            }
        }
    })
    .await
    .expect("custom tool turn must finish");
    assert_eq!(tool_ok, Some(true), "custom tool output: {tool_output}");
    assert!(matches!(
        finished,
        Event::TurnFinished {
            reason: FinishReason::Completed,
            ..
        }
    ));
    assert_eq!(
        fs::read_to_string(root.path().join("greeting.txt")).unwrap(),
        "hello Ada\n"
    );
}

#[tokio::test]
async fn outbound_guard_rejects_secret_input_before_storage_or_provider_use() {
    let root = TempDir::new();
    let provider = Arc::new(MockProvider::with_responses([vec![
        StreamEvent::TextDelta {
            text: "safe".into(),
        },
        StreamEvent::Finished { reason: None },
    ]]));
    let core = core(root.path(), provider);
    let session = core.new_session(None).await.unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text(
            "Do not send this: password = \"sample-secret-value\"",
        )))
        .await
        .unwrap();

    let error = next_event(&mut events, |event| matches!(event, Event::Error { .. })).await;
    assert!(matches!(
        error,
        Event::Error { message } if message.contains("input was blocked")
            && !message.contains("sample-secret-value")
    ));
    let failed = next_event(&mut events, |event| {
        matches!(event, Event::TurnFinished { .. })
    })
    .await;
    assert!(matches!(
        failed,
        Event::TurnFinished {
            reason: FinishReason::Failed,
            ..
        }
    ));

    session
        .handle()
        .submit(Op::UserInput(UserInput::text("ordinary task")))
        .await
        .unwrap();
    let text = next_event(
        &mut events,
        |event| matches!(event, Event::TextDelta { text, .. } if text == "safe"),
    )
    .await;
    assert!(matches!(text, Event::TextDelta { .. }));
    let completed = next_event(&mut events, |event| {
        matches!(event, Event::TurnFinished { .. })
    })
    .await;
    assert!(matches!(
        completed,
        Event::TurnFinished {
            reason: FinishReason::Completed,
            ..
        }
    ));
}

#[test]
fn malformed_provider_configuration_fails_before_network_use() {
    let root = TempDir::new();
    let mut config = config();
    config.active_provider = Some("custom".into());
    config.models.get_mut("mock-model").unwrap().provider = "custom".into();
    let result = CoreBuilder::from_config(config, root.path()).build();
    assert!(matches!(result, Err(NoniusError::Config(_))));
}

fn write_custom_command(home: &Path, name: &str, body: &str) {
    let directory = home.join("commands");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join(format!("{name}.md")),
        format!("---\ndescription: test command\n---\n{body}\n"),
    )
    .unwrap();
}

fn core_with_home(root: &Path, home: &Path) -> nonius_core::Core {
    CoreBuilder::from_config(config(), root)
        .with_provider(Arc::new(MockProvider::default()))
        .with_data_home(Some(home.to_path_buf()))
        .build()
        .unwrap()
}

#[test]
fn core_expands_custom_commands_with_arguments() {
    let root = TempDir::new();
    let home = root.path().join("home");
    write_custom_command(&home, "review", "Review $ARGUMENTS for release blockers.");
    let core = core_with_home(root.path(), &home);
    match core.resolve_input("/review auth token").unwrap() {
        InputCommand::Custom { name, args, prompt } => {
            assert_eq!(name, "review");
            assert_eq!(args, "auth token");
            assert_eq!(prompt, "Review auth token for release blockers.");
        }
        other => panic!("expected custom command, got {other:?}"),
    }
    assert!(matches!(
        core.resolve_input("/help").unwrap(),
        InputCommand::Builtin(BuiltinCommand::Help)
    ));
}

#[test]
fn core_rejects_custom_commands_that_need_arguments() {
    let root = TempDir::new();
    let home = root.path().join("home");
    write_custom_command(&home, "fix", "$ARGUMENTS");
    let core = core_with_home(root.path(), &home);
    let error = core.resolve_input("/fix").unwrap_err();
    assert!(error.to_string().contains("needs arguments"), "{error}");
    assert_eq!(core.command_names(), vec!["fix".to_string()]);
}

#[test]
fn core_loads_plugin_skills_commands_and_hooks() {
    let root = TempDir::new();
    let plugin_root = root.path().join("plugins/demo");
    fs::create_dir_all(plugin_root.join("skills/plugin")).unwrap();
    fs::create_dir_all(plugin_root.join("commands")).unwrap();
    fs::write(
        plugin_root.join("skills/plugin/SKILL.md"),
        "---\nname: plugin-skill\ndescription: Plugin skill.\n---\n\nBody.\n",
    )
    .unwrap();
    fs::write(
        plugin_root.join("commands/plugin-cmd.md"),
        "---\ndescription: Plugin command.\n---\n\nRun $ARGUMENTS\n",
    )
    .unwrap();
    fs::write(
        plugin_root.join("plugin.json"),
        r#"{"name":"demo","version":"1.0.0","hooks":[{"event":"before_tool","command":"guard"}]}"#,
    )
    .unwrap();

    let plugin = nonius_plugin::Plugin::load(&plugin_root).unwrap();
    let builder = CoreBuilder::from_config(config(), root.path().join("project"))
        .with_provider(Arc::new(MockProvider::default()))
        .with_data_home(Some(root.path().join("home")))
        .with_plugins(vec![plugin]);
    let skills = builder.skills_index().unwrap();
    assert_eq!(
        skills.get("plugin-skill").unwrap().description,
        "Plugin skill."
    );
    let commands = builder.command_index().unwrap();
    assert!(commands.get("plugin-cmd").is_some());
}

#[tokio::test]
async fn plan_only_session_stays_read_only_after_resume_and_is_scoped_to_its_workspace() {
    let first = TempDir::new();
    let second = TempDir::new();
    let data = TempDir::new();
    let database = data.path().join("sessions.sqlite3");
    let provider = Arc::new(RecordingProvider {
        script: MockProvider::with_responses((0..2).map(|_| {
            vec![
                StreamEvent::TextDelta {
                    text: "Review the proposed changes.".into(),
                },
                StreamEvent::Finished { reason: None },
            ]
        })),
        requests: Mutex::new(Vec::new()),
    });
    let open = |root: &Path| {
        CoreBuilder::from_config(config(), root)
            .with_provider(provider.clone())
            .with_session_store(SessionStore::open(&database).unwrap())
            .build()
            .unwrap()
    };

    let session = open(first.path()).new_plan_only_session().await.unwrap();
    let id = session.session_id().to_owned();
    let owner = open(first.path());
    let other = open(second.path());
    assert_eq!(owner.list_sessions().await.unwrap()[0].id, id);
    assert!(other.list_sessions().await.unwrap().is_empty());
    assert!(other.resume_session(&id).await.is_err());
    assert!(other.session_with_model(&id, "mock-model").await.is_err());

    let resumed = owner.resume_session(&id).await.unwrap();
    for session in [&session, &resumed.session] {
        let handle = session.handle();
        let mut events = handle.subscribe();
        handle
            .submit(Op::UserInput(UserInput::text("Plan a change")))
            .await
            .unwrap();
        let final_event = next_event(&mut events, |event| {
            matches!(
                event,
                Event::TurnFinished { .. } | Event::ApprovalRequested { .. }
            )
        })
        .await;
        assert!(matches!(
            final_event,
            Event::TurnFinished {
                reason: FinishReason::Completed,
                ..
            }
        ));
        handle.submit(Op::Shutdown).await.unwrap();
    }
    assert!(provider
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|request| request.tools.is_empty()));
}
