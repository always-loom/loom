//! Integration tests for the `nonius-skills` crate.

use nonius_skills::loader::{parse_skill_file, SkillError};
use nonius_skills::{SkillIndex, SkillRoot};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "nonius-skills-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            "test"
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

fn write_skill(root: &Path, name: &str, body: &str) -> PathBuf {
    let directory = root.join(name);
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("SKILL.md");
    fs::write(
        &path,
        format!("---\nname: {name}\ndescription: Description for {name}.\n---\n\n{body}\n"),
    )
    .unwrap();
    path
}

fn index_for(global: impl AsRef<Path>, project: impl AsRef<Path>) -> SkillIndex {
    let global = global.as_ref();
    let project = project.as_ref();
    SkillIndex::load(&[
        SkillRoot::global(global.to_path_buf()),
        SkillRoot::project(project.to_path_buf()),
    ])
    .unwrap()
}

#[test]
fn bundled_skills_are_available_and_user_skills_can_override_them() {
    let temp = TempDir::new();
    let global = temp.path().join("global");
    let project = temp.path().join("project");
    fs::create_dir_all(&global).unwrap();
    fs::create_dir_all(&project).unwrap();
    write_skill(&global, "caveman", "User version.");

    let index = SkillIndex::load_with_builtins(
        &[SkillRoot::global(global), SkillRoot::project(project)],
        temp.path().join("installed-builtins"),
    )
    .unwrap();

    assert_eq!(index.len(), 90);
    assert_eq!(
        index
            .entries()
            .filter(|entry| entry.source == nonius_skills::SkillSource::Builtin)
            .count(),
        89,
        "built-in entries: {:?}; warnings: {:#?}",
        index
            .entries()
            .filter(|entry| entry.source == nonius_skills::SkillSource::Builtin)
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        index.warnings()
    );
    assert_eq!(
        index.get("ab-testing").unwrap().source,
        nonius_skills::SkillSource::Builtin
    );
    assert!(index
        .load_content("frontend-design")
        .unwrap()
        .contains("interface"));
    assert_eq!(index.load_content("caveman").unwrap(), "User version.");
    assert_eq!(
        index.get("caveman").unwrap().source,
        nonius_skills::SkillSource::Global
    );
    assert!(temp
        .path()
        .join("installed-builtins/caveman/README.md")
        .is_file());
}

#[test]
fn loads_skills_from_both_roots_and_sorts_by_name() {
    let temp = TempDir::new();
    let global = temp.path().join("global");
    let project = temp.path().join("project");
    fs::create_dir_all(&global).unwrap();
    fs::create_dir_all(&project).unwrap();
    write_skill(&global, "zeta", "Global body.");
    write_skill(&project, "alpha", "Project body.");

    let index = index_for(&global, &project);
    let names: Vec<_> = index.entries().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, vec!["alpha", "zeta"]);
    assert_eq!(index.available().count(), 2);
    assert_eq!(index.load_content("alpha").unwrap(), "Project body.");
    assert_eq!(index.load_content("zeta").unwrap(), "Global body.");
}

#[test]
fn project_skill_overrides_global_with_the_same_name() {
    let temp = TempDir::new();
    let global = temp.path().join("global");
    let project = temp.path().join("project");
    fs::create_dir_all(&global).unwrap();
    fs::create_dir_all(&project).unwrap();
    write_skill(&global, "dup", "Global body.");
    let project_path = write_skill(&project, "dup", "Project body.");

    let index = index_for(&global, &project);
    assert_eq!(index.load_content("dup").unwrap(), "Project body.");
    let entry = index.get("dup").unwrap();
    assert_eq!(entry.path, project_path);
    assert_eq!(entry.source, nonius_skills::SkillSource::Project);
}

#[test]
fn malformed_skill_is_a_warning_and_does_not_fail_the_index() {
    let temp = TempDir::new();
    let global = temp.path().join("global");
    let project = temp.path().join("project");
    fs::create_dir_all(&global).unwrap();
    fs::create_dir_all(&project).unwrap();
    write_skill(&global, "good", "Still usable.");
    fs::create_dir_all(global.join("broken")).unwrap();
    fs::write(
        global.join("broken/SKILL.md"),
        "---\nname: broken\ndescription: Missing body\n---",
    )
    .unwrap();

    let index = index_for(&global, &project);
    assert_eq!(index.available().count(), 1);
    assert_eq!(index.load_content("good").unwrap(), "Still usable.");
    assert_eq!(index.warnings().len(), 1);
    assert!(index.warnings()[0].path.ends_with("broken/SKILL.md"));
    assert!(index.render_list().contains("Warnings:"));
}

#[test]
fn disabled_skill_is_listed_but_not_available_or_loadable_by_model() {
    let temp = TempDir::new();
    let global = temp.path().join("global");
    fs::create_dir_all(&global).unwrap();
    let path = global.join("manual");
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("SKILL.md"),
        "---\nname: manual\ndescription: Only for humans.\ndisable-model-invocation: true\n---\n\nManual body.\n",
    )
    .unwrap();

    let index = index_for(&global, temp.path().join("missing-project"));
    assert_eq!(index.len(), 1);
    assert_eq!(index.available().count(), 0);
    assert!(index.render_list().contains("(disabled)"));
    assert!(matches!(
        index.load_content("manual"),
        Err(SkillError::Disabled { .. })
    ));
}

#[test]
fn load_content_returns_latest_body_and_rejects_unknown_disabled_and_stale() {
    let temp = TempDir::new();
    let global = temp.path().join("global");
    fs::create_dir_all(&global).unwrap();
    let path = write_skill(&global, "live", "Version one.");

    let index = index_for(&global, temp.path().join("missing-project"));
    assert_eq!(index.load_content("live").unwrap(), "Version one.");

    fs::write(
        &path,
        "---\nname: live\ndescription: Description for live.\n---\n\nVersion two.\n",
    )
    .unwrap();
    assert_eq!(index.load_content("live").unwrap(), "Version two.");

    assert!(matches!(
        index.load_content("missing"),
        Err(SkillError::Unknown { .. })
    ));

    fs::write(
        &path,
        "---\nname: renamed\ndescription: Description for live.\n---\n\nBody.\n",
    )
    .unwrap();
    assert!(matches!(
        index.load_content("live"),
        Err(SkillError::Stale { .. })
    ));
}

#[test]
fn non_directory_root_is_an_error() {
    let temp = TempDir::new();
    let file = temp.path().join("not-a-directory");
    fs::write(&file, "x").unwrap();

    let error = SkillIndex::load(&[SkillRoot::global(file)]).unwrap_err();
    assert!(matches!(error, SkillError::Invalid { .. }));
}

#[test]
fn parse_skill_file_reads_body_and_metadata() {
    let temp = TempDir::new();
    let path = write_skill(temp.path(), "example", "Body line.\nSecond line.");

    let skill = parse_skill_file(&path).unwrap();
    assert_eq!(skill.name, "example");
    assert_eq!(skill.description, "Description for example.");
    assert!(!skill.disabled);
    assert_eq!(skill.body, "Body line.\nSecond line.");
}
