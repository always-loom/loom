//! Abstraction for stopping a process tree when an operation is cancelled.

use std::io;

use crate::os::Os;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessId(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KillStrategy {
    UnixProcessGroup,
    WindowsJobObject,
}

impl KillStrategy {
    pub const fn for_os(os: Os) -> Self {
        match os {
            Os::Linux | Os::Macos => Self::UnixProcessGroup,
            Os::Windows => Self::WindowsJobObject,
        }
    }
}

/// OS-specific implementation that stops a process and all of its descendants.
pub trait ProcessTreeKiller {
    fn kill_tree(&self, process_id: ProcessId) -> io::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_tree_kill_strategy_for_each_supported_os() {
        assert_eq!(
            KillStrategy::for_os(Os::Linux),
            KillStrategy::UnixProcessGroup
        );
        assert_eq!(
            KillStrategy::for_os(Os::Macos),
            KillStrategy::UnixProcessGroup
        );
        assert_eq!(
            KillStrategy::for_os(Os::Windows),
            KillStrategy::WindowsJobObject
        );
    }
}
