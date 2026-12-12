//! Tool permission evaluation, session approval storage, and diff previews.
pub mod diff;
pub mod path_trust;
pub mod prompt;
pub mod rules;

pub use prompt::{parse_approval, ApprovalPrompt};
pub use rules::{PermissionAction, PermissionManager, PermissionOutcome, PermissionRequest};
