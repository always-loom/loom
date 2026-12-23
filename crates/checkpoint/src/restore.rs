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
