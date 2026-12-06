//! File snapshots before edits; undo/rewind (shadow Git repository).
//!
//! The store keeps a bare Git repository outside the workspace. Each commit is a
//! full snapshot of the non-ignored workspace files, so restoring a commit is a
//! Git checkout plus removal of files that were added after it. The workspace
//! itself is never turned into a second working tree, which keeps the shadow
//! repository independent of the project's own `.git` directory.

pub mod restore;
pub mod shadow_repo;
pub mod snapshot;

pub use shadow_repo::{workspace_id, ShadowRepo};
pub use snapshot::{Checkpoint, CheckpointStore};
