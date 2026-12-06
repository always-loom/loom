use loom_config::{Config, CustomToolConfig, CustomToolSettings, ModelConfig};
use loom_core::CoreBuilder;
use loom_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
    LoomError, StreamEvent,
};
use loom_provider::mock::MockProvider;
use loom_session::SessionStore;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::broadcast;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let sequence = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("loom-core-test-{}-{sequence}", std::process::id()));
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

fn core(root: &Path, provider: Arc<MockProvider>) -> loom_core::Core {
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

#[tokio::test]
async fn assembled_core_runs_custom_tool_after_approval() {
    let root = TempDir::new();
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
    use std::os::unix::fs::PermissionsExt;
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
    assert!(matches!(result, Err(LoomError::Config(_))));
}
