use nonius_checkpoint::CheckpointStore;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{sequence}", std::process::id()));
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

fn open(workspace: &Path, temp: &TempDir) -> CheckpointStore {
    CheckpointStore::open(workspace, &temp.path().join("home")).unwrap()
}

#[test]
fn snapshot_undo_and_rewind_restore_tracked_files_and_created_files() {
    let temp = TempDir::new("nonius-checkpoint-basic");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("sub")).unwrap();
    fs::write(workspace.join("a.txt"), "one\n").unwrap();
    fs::write(workspace.join("sub/b.txt"), "two\n").unwrap();
    let store = open(&workspace, &temp);

    let first = store
        .snapshot("initial")
        .unwrap()
        .expect("first checkpoint");
    fs::write(workspace.join("a.txt"), "two\n").unwrap();
    fs::write(workspace.join("created.txt"), "new\n").unwrap();
    fs::remove_file(workspace.join("sub/b.txt")).unwrap();
    let second = store.snapshot("edit").unwrap().expect("second checkpoint");
    assert_ne!(first.id, second.id);
    assert_eq!(store.list(0).unwrap().len(), 2);

    // Undo restores the newest checkpoint, i.e. the state the last
    // mutating tool started from.
    fs::write(workspace.join("a.txt"), "three\n").unwrap();
    fs::write(workspace.join("extra.txt"), "extra\n").unwrap();
    let undone = store.undo().unwrap();
    assert_eq!(undone.id, second.id);
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "two\n"
    );
    // Undo restores the newest checkpoint exactly, including removing untracked files.
    assert!(!workspace.join("extra.txt").exists());

    // Rewinding further back removes files that only exist in later snapshots.
    assert_eq!(store.rewind("initial").unwrap().id, first.id);
    assert_eq!(
        fs::read_to_string(workspace.join("a.txt")).unwrap(),
        "one\n"
    );
    assert!(!workspace.join("created.txt").exists());
    assert_eq!(
        fs::read_to_string(workspace.join("sub/b.txt")).unwrap(),
        "two\n"
    );
}

#[test]
fn rewind_accepts_full_id_prefix_and_one_based_index() {
    let temp = TempDir::new("nonius-checkpoint-resolve");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("note.txt"), "one\n").unwrap();
    let store = open(&workspace, &temp);

    store.snapshot("one").unwrap();
    fs::write(workspace.join("note.txt"), "two\n").unwrap();
    store.snapshot("two").unwrap();
    fs::write(workspace.join("note.txt"), "three\n").unwrap();
    let third = store.snapshot("three").unwrap().unwrap();

    let second = store.list(0).unwrap()[1].id.clone();
    assert_eq!(store.rewind("2").unwrap().id, second);
    assert_eq!(
        fs::read_to_string(workspace.join("note.txt")).unwrap(),
        "two\n"
    );

    let first = store.list(0).unwrap().last().unwrap().clone();
    assert_eq!(store.rewind(&first.short_id).unwrap().id, first.id);
    assert_eq!(
        fs::read_to_string(workspace.join("note.txt")).unwrap(),
        "one\n"
    );

    assert_eq!(store.rewind("three").unwrap().id, third.id);
    assert_eq!(
        fs::read_to_string(workspace.join("note.txt")).unwrap(),
        "three\n"
    );
    assert!(store.rewind("does-not-exist").is_err());
}

#[test]
fn snapshot_is_skipped_when_the_workspace_is_unchanged() {
    let temp = TempDir::new("nonius-checkpoint-noop");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("keep.txt"), "keep\n").unwrap();
    let store = open(&workspace, &temp);

    assert!(store.snapshot("first").unwrap().is_some());
    assert!(store.snapshot("second").unwrap().is_none());
    assert_eq!(store.list(0).unwrap().len(), 1);
    assert_eq!(store.list(1).unwrap()[0].message, "first");
}

#[test]
fn preserves_crlf_bom_executable_bit_and_symlinks() {
    let temp = TempDir::new("nonius-checkpoint-metadata");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let file = workspace.join("file.txt");
    fs::write(&file, b"\xEF\xBB\xBFone\r\ntwo\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(workspace.join("target.txt"), "target\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("target.txt", workspace.join("link.txt")).unwrap();

    let store = open(&workspace, &temp);
    store.snapshot("metadata").unwrap();
    fs::write(&file, b"changed\r\n").unwrap();
    store.snapshot("changed").unwrap();
    store.rewind("metadata").unwrap();

    assert_eq!(fs::read(&file).unwrap(), b"\xEF\xBB\xBFone\r\ntwo\r\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(fs::metadata(&file).unwrap().permissions().mode() & 0o111, 0);
        assert_eq!(
            fs::read_link(workspace.join("link.txt")).unwrap(),
            Path::new("target.txt")
        );
    }
}

#[cfg(unix)]
#[test]
fn handles_filenames_with_newlines_and_nested_git_directories() {
    let temp = TempDir::new("nonius-checkpoint-names");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("repo/.git")).unwrap();
    fs::write(workspace.join("repo/.git/config"), "not a real repo\n").unwrap();
    fs::write(workspace.join("repo/file.txt"), "nested\n").unwrap();
    let weird = workspace.join("line\nbreak.txt");
    fs::write(&weird, "weird\n").unwrap();

    let store = open(&workspace, &temp);
    store.snapshot("names").unwrap();
    fs::write(&weird, "changed\n").unwrap();
    fs::write(workspace.join("repo/file.txt"), "nested changed\n").unwrap();
    store.snapshot("changed").unwrap();
    store.rewind("names").unwrap();

    assert_eq!(fs::read_to_string(&weird).unwrap(), "weird\n");
    assert_eq!(
        fs::read_to_string(workspace.join("repo/file.txt")).unwrap(),
        "nested\n"
    );
}
