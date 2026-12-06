//! OS-specific code that can be tested on Linux: pure functions that accept `Os`/`PathStyle`/`ShellKind`
//! as parameters (rather than using `cfg!` in the logic), plus thin wrappers for code that must use OS APIs.
//! See `docs/PLATFORMS.md`.
pub mod dirs;
pub mod exec;
pub mod os;
pub mod paths;
pub mod process;
pub mod shell;
pub mod terminal;
