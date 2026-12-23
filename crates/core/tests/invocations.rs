use nonius_config::{Config, ModelConfig};
use nonius_core::CoreBuilder;
use nonius_provider::mock::MockProvider;
use nonius_session::SessionStore;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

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

fn core_with_skill(skill: &str, description: &str, body: &str) -> (nonius_core::Core, TempDir) {
    let root = TempDir::new();
    let directory = root.path().join(".nonius/skills").join(skill);
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("SKILL.md"),
        format!("---\nname: {skill}\ndescription: {description}\n---\n{body}\n"),
    )
    .unwrap();
    let core = CoreBuilder::from_config(config(), root.path())
        .with_provider(Arc::new(MockProvider::new()))
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    (core, root)
}

fn core() -> (nonius_core::Core, TempDir) {
    core_with_skill("placeholder", "Placeholder skill", "Placeholder body.")
}

#[test]
fn resolves_tool_from_one_required_string() {
    let (core, _root) = core();
    let command = core.resolve_input("/read Cargo.toml").unwrap();
    assert_eq!(
        command,
        nonius_core::InputCommand::Tool {
            name: "read".into(),
            arguments: r#"{"path":"Cargo.toml"}"#.into(),
        }
    );
}

#[test]
fn resolves_tool_from_json_object() {
    let (core, _root) = core();
    let command = core
        .resolve_input(r#"/grep {"pattern":"TODO","path":"src"}"#)
        .unwrap();
    assert_eq!(
        command,
        nonius_core::InputCommand::Tool {
            name: "grep".into(),
            arguments: r#"{"pattern":"TODO","path":"src"}"#.into(),
        }
    );
}

#[test]
fn tool_without_arguments_requires_json_usage() {
    let (core, _root) = core();
    let error = core.resolve_input("/read").unwrap_err().to_string();
    assert!(error.contains("Usage: /read <path>"), "{error}");
}

#[test]
fn unknown_mcp_tool_is_accepted_before_server_starts() {
    let (core, _root) = core();
    let command = core
        .resolve_input(r#"/mcp__github__create_issue {"title":"x"}"#)
        .unwrap();
    assert!(matches!(command, nonius_core::InputCommand::Tool { .. }));
}

#[test]
fn resolves_skill_and_expands_mentions() {
    let (core, _root) = core_with_skill("pdf", "Read PDF files", "Use the PDF workflow.");
    assert!(matches!(
        core.resolve_input("/pdf show page 2").unwrap(),
        nonius_core::InputCommand::Skill { .. }
    ));
    let expanded = core
        .expand_skill_mentions("read @skill:pdf then summarize")
        .unwrap();
    assert_eq!(expanded, "read Use the PDF workflow. then summarize");
    assert!(core
        .expand_skill_mentions("mail a@skill:pdf")
        .unwrap()
        .contains("a@skill:pdf"));
    assert!(core.expand_skill_mentions("@skill:missing").is_err());
}
