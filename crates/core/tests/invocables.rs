use nonius_config::{Config, ModelConfig};
use nonius_core::{CoreBuilder, InvocableKind};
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

fn core(root: &Path) -> nonius_core::Core {
    CoreBuilder::from_config(config(), root)
        .with_provider(Arc::new(MockProvider::new()))
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap()
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn invocables_merge_commands_skills_tools_and_builtins() {
    let root = TempDir::new();
    write(
        root.path(),
        ".nonius/commands/review.md",
        "---\ndescription: Review the diff\nargument-hint: <files...>\n---\nReview $ARGUMENTS\n",
    );
    write(
        root.path(),
        ".nonius/skills/pdf/SKILL.md",
        "---\nname: pdf\ndescription: Read and edit PDF files\n---\nUse the PDF workflow.\n",
    );
    let core = core(root.path());
    let items = core.invocables();
    let get = |name: &str| items.iter().find(|item| item.name == name).unwrap();
    assert!(!get("help").description.is_empty());
    assert_eq!(get("review").argument_hint.as_deref(), Some("<files...>"));
    assert_eq!(get("read").argument_hint.as_deref(), Some("<path>"));
    assert_eq!(get("task").kind, InvocableKind::Tool);
    assert_eq!(get("task").argument_hint.as_deref(), Some("<tasks>"));
    assert_eq!(get("pdf").kind, InvocableKind::Skill);
}

#[test]
fn custom_command_wins_over_same_named_tool() {
    let root = TempDir::new();
    write(
        root.path(),
        ".nonius/commands/read.md",
        "---\ndescription: Custom read\n---\nRead something.\n",
    );
    let core = core(root.path());
    let read = core
        .invocables()
        .into_iter()
        .find(|item| item.name == "read")
        .unwrap();
    assert_eq!(read.kind, InvocableKind::Custom);
    assert_eq!(read.description, "Custom read");
}

#[test]
fn search_skills_accepts_skill_prefix_and_name_substring() {
    let root = TempDir::new();
    write(
        root.path(),
        ".nonius/skills/pdf/SKILL.md",
        "---\nname: pdf\ndescription: Read PDF files\n---\nUse the PDF workflow.\n",
    );
    write(
        root.path(),
        ".nonius/skills/spreadsheet/SKILL.md",
        "---\nname: spreadsheet\ndescription: Work with sheets\n---\nUse the spreadsheet workflow.\n",
    );
    let core = core(root.path());
    let pdf_matches = core.search_skills("skill:p", 90);
    assert!(pdf_matches.iter().any(|item| item.name == "pdf"));
    let sheet_matches = core.search_skills("sheet", 90);
    assert!(sheet_matches.iter().any(|item| item.name == "spreadsheet"));
}
