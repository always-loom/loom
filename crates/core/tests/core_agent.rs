use loom_config::{Config, CustomToolConfig, CustomToolSettings, ModelConfig};
use loom_core::{BuiltinCommand, CoreBuilder, InputCommand};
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

fn write_custom_command(home: &Path, name: &str, body: &str) {
    let directory = home.join("commands");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join(format!("{name}.md")),
        format!("---\ndescription: test command\n---\n{body}\n"),
    )
    .unwrap();
}

fn core_with_home(root: &Path, home: &Path) -> loom_core::Core {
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

    let plugin = loom_plugin::Plugin::load(&plugin_root).unwrap();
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
