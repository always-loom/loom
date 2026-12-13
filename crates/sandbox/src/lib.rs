//! Sandbox policies, command rules, and cross-platform launchers.
pub mod execpolicy;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod macos;
pub mod policy;
pub mod windows;
#[cfg(any(windows, test))]
mod windows_stage;

pub use execpolicy::{CommandDecision, ExecPolicy};
pub use policy::{SandboxBackend, SandboxLaunch, SandboxPolicy};
