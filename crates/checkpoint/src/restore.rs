//! Restoring an earlier checkpoint into the workspace.

use crate::snapshot::{Checkpoint, CheckpointStore};
use nonius_protocol::{NoniusError, Result};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;

impl CheckpointStore {
    /// Restore the workspace to the newest checkpoint, then make that the head of
    /// the checkpoint history.
    pub fn undo(&self) -> Result<Checkpoint> {
        let _lock = self.repo.lock()?;
        let head = self.repo.head_commit()?.ok_or_else(|| {
            NoniusError::Internal("checkpoint: there are no checkpoints yet".into())
        })?;
        self.restore_locked(&head)
    }

    /// Restore the workspace to the checkpoint named by `target` (full id, unique
    /// prefix, message fragment, or 1-based newest-first index).
    pub fn rewind(&self, target: &str) -> Result<Checkpoint> {
        let _lock = self.repo.lock()?;
        let id = self.resolve(target)?;
        self.restore_locked(&id)
    }

    fn restore_locked(&self, target_id: &str) -> Result<Checkpoint> {
        let head = self.repo.head_commit()?;
        if head.as_deref() == Some(target_id) {
            self.repo
                .run(true, &["checkout", "-f", target_id, "--", "."])?;
            self.repo.clean_worktree()?;
            self.repo.run(false, &["read-tree", target_id])?;
            return self.checkpoint_by_id(target_id);
        }

        let checkout = self
            .repo
            .run(true, &["checkout", "-f", target_id, "--", "."]);
        if let Err(error) = checkout {
            // Leave the workspace as it was if the target cannot be applied.
            if let Some(head) = head.as_deref() {
                let _ = self.repo.run(true, &["checkout", "-f", head, "--", "."]);
            }
            return Err(error);
        }

        let target_paths: HashSet<String> = self.ls_tree(target_id)?.into_iter().collect();
        if let Some(head) = head.as_deref() {
            for path in self.ls_tree(head)? {
                if target_paths.contains(&path) {
                    continue;
                }
                let full = self.repo.worktree().join(&path);
                if full
                    .file_name()
                    .is_some_and(crate::snapshot::is_secret_filename)
                {
                    continue;
                }
                match fs::symlink_metadata(&full) {
                    Ok(metadata) if metadata.is_dir() => {
                        // The target replaced a file with a directory; keep it.
                        continue;
                    }
                    Ok(_) => {
                        fs::remove_file(&full).map_err(|error| {
                            NoniusError::Internal(format!(
                                "checkpoint: could not remove restored path {path}: {error}"
                            ))
                        })?;
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(NoniusError::Internal(format!(
                            "checkpoint: could not inspect restored path {path}: {error}"
                        )))
                    }
                }
            }
        }

        self.repo.clean_worktree()?;
        self.repo.run(false, &["read-tree", target_id])?;
        self.repo
            .run(false, &["update-ref", "refs/heads/main", target_id])?;
        self.checkpoint_by_id(target_id)
    }

    fn ls_tree(&self, commit: &str) -> Result<Vec<String>> {
        let output = self
            .repo
            .output(false, &["ls-tree", "-r", "--name-only", "-z", commit])?;
        Ok(output
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "nonius-checkpoint-restore-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn undo_preserves_unsnapshotted_secret_files_and_cleans_ordinary_untracked() {
        let workspace = TestDir::new("ws");
        let data_home = TestDir::new("home");
        fs::write(workspace.0.join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(workspace.0.join(".env"), "API_KEY=dummy-value\n").unwrap();
        let nested = workspace.0.join("certs");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("demo.pem"), "DUMMY PEM\n").unwrap();

        let store = CheckpointStore::open(&workspace.0, &data_home.0).unwrap();
        store.snapshot("initial").unwrap();

        // Simulate agent editing tracked file and creating an ordinary untracked file.
        fs::write(workspace.0.join("main.rs"), "fn main() { panic!(); }\n").unwrap();
        fs::write(workspace.0.join("scratch.txt"), "remove me\n").unwrap();

        store.undo().unwrap();

        assert_eq!(
            fs::read_to_string(workspace.0.join("main.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert!(!workspace.0.join("scratch.txt").exists());
        assert_eq!(
            fs::read_to_string(workspace.0.join(".env")).unwrap(),
            "API_KEY=dummy-value\n"
        );
        assert_eq!(
            fs::read_to_string(nested.join("demo.pem")).unwrap(),
            "DUMMY PEM\n"
        );
    }

    #[test]
    fn undo_preserves_gitignored_files_nested_ignores_and_respects_negation() {
        let workspace = TestDir::new("gitignore");
        let data_home = TestDir::new("gitignore-home");
        fs::write(
            workspace.0.join(".gitignore"),
            "target/\n*.local\n!keep.local\n",
        )
        .unwrap();
        fs::write(workspace.0.join("main.rs"), "fn main() {}\n").unwrap();
        let target_dir = workspace.0.join("target");
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(target_dir.join("out"), "build artifact").unwrap();
        fs::write(workspace.0.join("notes.local"), "personal notes").unwrap();
        fs::write(workspace.0.join(".env"), "SECRET=dummy").unwrap();
        let sub = workspace.0.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".gitignore"), "*.cache\n").unwrap();
        fs::write(sub.join("data.cache"), "cached").unwrap();

        let store = CheckpointStore::open(&workspace.0, &data_home.0).unwrap();
        store.snapshot("initial").unwrap();

        // Untracked file matching negation pattern and ordinary untracked file.
        fs::write(workspace.0.join("keep.local"), "should be cleaned").unwrap();
        fs::write(workspace.0.join("scratch.txt"), "remove me").unwrap();

        store.undo().unwrap();

        assert_eq!(
            fs::read_to_string(target_dir.join("out")).unwrap(),
            "build artifact"
        );
        assert_eq!(
            fs::read_to_string(workspace.0.join("notes.local")).unwrap(),
            "personal notes"
        );
        assert_eq!(
            fs::read_to_string(workspace.0.join(".env")).unwrap(),
            "SECRET=dummy"
        );
        assert_eq!(
            fs::read_to_string(sub.join("data.cache")).unwrap(),
            "cached"
        );
        assert!(!workspace.0.join("keep.local").exists());
        assert!(!workspace.0.join("scratch.txt").exists());
    }
}
