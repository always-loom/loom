//! Event hooks for session start, messages, and tool calls.
//!
//! Hooks are shell commands from `[[hooks]]` in `nonius.toml`. Each matching
//! command receives a JSON payload on stdin and may block a `before_tool`
//! call by exiting non-zero; the reason is its stderr or stdout.

pub mod events;
pub mod matcher;
pub mod runner;

pub use events::{HookInput, HookReport};
pub use runner::HookRunner;
