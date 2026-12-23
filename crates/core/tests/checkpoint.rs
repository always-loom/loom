use nonius_config::{Config, ModelConfig};
use nonius_core::CoreBuilder;
use nonius_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
    StreamEvent,
};
use nonius_provider::mock::MockProvider;
use nonius_session::SessionStore;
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
        let path = std::env::temp_dir().join(format!(
            "nonius-core-checkpoint-test-{}-{sequence}",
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

async fn next_event(
    events: &mut broadcast::Receiver<Event>,
    matches: impl Fn(&Event) -> bool,
) -> Event {
    let mut observed = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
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
async fn mutating_tools_are_checkpointed_and_undo_restores_the_previous_workspace() {
    let root = TempDir::new();
    fs::write(root.path().join("note.txt"), "v1\n").unwrap();
    let provider = Arc::new(MockProvider::with_responses([
        vec![
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("write-call".into()),
                name: Some("write".into()),
                arguments_delta: r#"{"path":"note.txt","content":"v2\n"}"#.into(),
            },
            StreamEvent::Finished {
                reason: Some("tool_calls".into()),
            },
        ],
        vec![
            StreamEvent::TextDelta {
                text: "Updated.".into(),
            },
            StreamEvent::Finished {
                reason: Some("stop".into()),
            },
        ],
    ]));

    let core = CoreBuilder::from_config(config(), root.path())
        .with_provider(provider)
        .with_session_store(SessionStore::in_memory().unwrap())
        .with_data_home(Some(root.path().join("home")))
        .build()
        .unwrap();
    assert!(core.checkpoint_available());

    let session = core
        .new_session(Some("update the note".into()))
        .await
        .unwrap();
    let mut events = session.handle().subscribe();
    session
        .handle()
        .submit(Op::UserInput(UserInput::text("Update note.txt to v2.")))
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
        "v2\n"
    );

    let checkpoints = core.checkpoints(10).unwrap();
    let before = checkpoints
        .iter()
        .find(|checkpoint| checkpoint.message == "before write")
        .unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("note.txt")).unwrap(),
        "v2\n"
    );

    let undone = core.checkpoint_undo().unwrap();
    assert_eq!(undone.id, before.id);
    assert_eq!(
        fs::read_to_string(root.path().join("note.txt")).unwrap(),
        "v1\n"
    );

    // Undo is a restore of the newest checkpoint, so repeating it is idempotent.
    let undone_again = core.checkpoint_undo().unwrap();
    assert_eq!(undone_again.id, before.id);
    assert_eq!(
        fs::read_to_string(root.path().join("note.txt")).unwrap(),
        "v1\n"
    );

    // Rewind to the pre-edit checkpoint after creating a newer snapshot.
    fs::write(root.path().join("note.txt"), "v3\n").unwrap();
    core.checkpoint().unwrap().snapshot("manual").unwrap();
    let rewound = core.checkpoint_rewind(&before.id).unwrap();
    assert_eq!(rewound.id, before.id);
    assert_eq!(
        fs::read_to_string(root.path().join("note.txt")).unwrap(),
        "v1\n"
    );
}
