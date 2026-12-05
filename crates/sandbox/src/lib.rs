//! Kebijakan sandbox, aturan perintah, dan launcher lintas platform.
pub mod execpolicy;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod macos;
pub mod policy;
pub mod windows;

pub use execpolicy::{CommandDecision, ExecPolicy};
pub use policy::{SandboxBackend, SandboxLaunch, SandboxPolicy};
