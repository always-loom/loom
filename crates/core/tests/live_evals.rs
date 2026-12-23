//! Regression evaluation harness using live models (Roadmap Phase 5).
//!
//! All tests use `#[ignore]` so normal `cargo test` runs stay offline.
//! Run them through `evals/run.sh` or:
//! `NONIUS_EVAL_ENDPOINT=... NONIUS_EVAL_API_KEY=... cargo test -p nonius-core --test live_evals -- --ignored --nocapture`

use nonius_config::{env::Environment, paths::ConfigPaths, ConfigLoader};
use nonius_core::{
    provider_setup::{discover_target_details, DiscoveryTarget},
    Core, CoreBuilder,
};
use nonius_protocol::{
    event::{Event, FinishReason},
    op::{Approval, Op, UserInput},
};
use nonius_provider::discovery::Flavor;
use nonius_session::SessionStore;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("nonius-eval-{}-{id}", std::process::id()));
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

fn eval_env() -> (String, String, String) {
    let endpoint = std::env::var("NONIUS_EVAL_ENDPOINT")
        .unwrap_or_else(|_| "http://127.0.0.1:20128/v1".into());
    let key =
        std::env::var("NONIUS_EVAL_API_KEY").expect("set NONIUS_EVAL_API_KEY to run live_evals");
    let model = std::env::var("NONIUS_EVAL_MODEL")
        .unwrap_or_else(|_| "nous/upstage/solar-mini4:free".into());
    (endpoint, key, model)
}

fn build_core(toml: &str, key: &str, workspace: &Path) -> Core {
    let environment = Environment::from([("NONIUS_EVAL_API_KEY".into(), key.to_owned())]);
    let config = ConfigLoader::new(ConfigPaths::default())
        .load_with_overrides(Some(toml), None, &environment)
        .unwrap();
    CoreBuilder::from_config(config, workspace)
        .with_environment(environment)
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap()
}

async fn run_turn(core: &Core, prompt: &str) -> (String, Vec<Event>) {
    let session = core.new_session(None).await.unwrap();
    let handle = session.handle();
    let mut rx = handle.subscribe();
    handle
        .submit(Op::UserInput(UserInput::text(prompt)))
        .await
        .unwrap();

    let mut text = String::new();
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let event = rx.recv().await.unwrap();
            match &event {
                Event::TextDelta { text: delta, .. } => text.push_str(delta),
                Event::ApprovalRequested { call_id, .. } => {
                    let _ = handle
                        .submit(Op::ApprovalDecision {
                            call_id: call_id.clone(),
                            decision: Approval::Allow,
                        })
                        .await;
                }
                Event::TurnFinished { reason, .. } => {
                    events.push(event.clone());
                    break *reason;
                }
                _ => {}
            }
            events.push(event);
        }
    })
    .await
    .expect("turn timed out");

    assert_eq!(outcome, FinishReason::Completed, "events: {events:?}");
    let _ = handle.submit(Op::Shutdown).await;
    (text, events)
}

#[tokio::test]
#[ignore = "requires live model endpoint via NONIUS_EVAL_API_KEY"]
async fn eval_openai_discovery_and_tool_calling() {
    let (endpoint, key, model) = eval_env();
    let discovered = discover_target_details(DiscoveryTarget {
        flavor: Flavor::OpenAi,
        endpoint: Some(endpoint.clone()),
        key: Some(key.clone()),
    })
    .await
    .unwrap();
    assert!(!discovered.is_empty(), "expected at least one model");

    let dir = TempDir::new();
    fs::write(dir.path().join("eval_note.txt"), "NONIUS_EVAL_TOKEN_42\n").unwrap();
    let toml = format!(
        "version = 1\ndefault_model = \"{model}\"\n[providers.eval]\nbase_url = \"{endpoint}\"\napi_key_env = \"NONIUS_EVAL_API_KEY\"\n[models.\"{model}\"]\nprovider = \"eval\"\nsupports_tools = true\n"
    );
    let core = build_core(&toml, &key, dir.path());
    let (reply, _) = run_turn(
        &core,
        "Read eval_note.txt using the read tool and reply with the exact token inside it.",
    )
    .await;
    assert!(reply.contains("NONIUS_EVAL_TOKEN_42"), "reply: {reply}");
}

#[tokio::test]
#[ignore = "requires live model endpoint via NONIUS_EVAL_API_KEY"]
async fn eval_compaction() {
    let (endpoint, key, model) = eval_env();
    let dir = TempDir::new();
    let toml = format!(
        "version = 1\ndefault_model = \"{model}\"\n[providers.eval]\nbase_url = \"{endpoint}\"\napi_key_env = \"NONIUS_EVAL_API_KEY\"\n[models.\"{model}\"]\nprovider = \"eval\"\n"
    );
    let core = build_core(&toml, &key, dir.path());
    let session = core.new_session(None).await.unwrap();
    let handle = session.handle();
    let mut rx = handle.subscribe();

    for prompt in ["Remember the codeword PINEAPPLE.", "Reply with OK."] {
        handle
            .submit(Op::UserInput(UserInput::text(prompt)))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if let Event::TurnFinished { reason, .. } = rx.recv().await.unwrap() {
                    assert_eq!(reason, FinishReason::Completed);
                    break;
                }
            }
        })
        .await
        .unwrap();
    }

    handle.submit(Op::Compact).await.unwrap();
    let (before, after) = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match rx.recv().await.unwrap() {
                Event::Compacted { before, after } => break (before, after),
                Event::Error { message } => panic!("compaction error: {message}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(after <= before, "before={before} after={after}");
    let _ = handle.submit(Op::Shutdown).await;
}

#[tokio::test]
#[ignore = "requires live model endpoint via NONIUS_EVAL_API_KEY"]
async fn eval_fallback_to_live_model() {
    let (endpoint, key, model) = eval_env();
    let dir = TempDir::new();
    let toml = format!(
        "version = 1\ndefault_model = \"broken-model\"\n\
         [providers.broken]\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key_env = \"NONIUS_EVAL_API_KEY\"\n\
         [providers.eval]\nbase_url = \"{endpoint}\"\napi_key_env = \"NONIUS_EVAL_API_KEY\"\n\
         [models.\"broken-model\"]\nprovider = \"broken\"\nfallback_models = [\"{model}\"]\n\
         [models.\"{model}\"]\nprovider = \"eval\"\n"
    );
    let core = build_core(&toml, &key, dir.path());
    let (reply, events) = run_turn(&core, "Reply with OK.").await;
    assert!(!reply.trim().is_empty());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::ProviderFallback { .. })),
        "expected ProviderFallback in {events:?}"
    );
}

#[tokio::test]
#[ignore = "requires live model endpoint via NONIUS_EVAL_API_KEY"]
async fn eval_anthropic_proxy() {
    let (endpoint, key, model) = eval_env();
    let anthropic_base = std::env::var("NONIUS_EVAL_ANTHROPIC_ENDPOINT")
        .unwrap_or_else(|_| endpoint.trim_end_matches("/v1").to_owned());
    let dir = TempDir::new();
    let toml = format!(
        "version = 1\ndefault_model = \"{model}\"\n\
         [providers.anthro]\nbase_url = \"{anthropic_base}\"\nprotocol = \"anthropic\"\napi_key_env = \"NONIUS_EVAL_API_KEY\"\n\
         [models.\"{model}\"]\nprovider = \"anthro\"\n"
    );
    let core = build_core(&toml, &key, dir.path());
    let (reply, _) = run_turn(&core, "Reply with OK.").await;
    assert!(!reply.trim().is_empty());
}
