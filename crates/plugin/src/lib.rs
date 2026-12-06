//! Bundel plugin: skills + MCP + command + hook.

pub mod hook_bridge;
pub mod loader;
pub mod manifest;

pub use hook_bridge::bridge;
pub use loader::Plugin;
pub use manifest::{HookSpec, PluginManifest};
