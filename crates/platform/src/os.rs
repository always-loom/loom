//! OS and path/shell family types used as inputs to cross-platform logic.

/// Operating systems supported by Nonius.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

impl Os {
    /// Identify the operating system on which the Nonius process is running.
    pub const fn current() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            Some(Self::Linux)
        }
        #[cfg(target_os = "macos")]
        {
            Some(Self::Macos)
        }
        #[cfg(target_os = "windows")]
        {
            Some(Self::Windows)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            None
        }
    }

    pub const fn path_style(self) -> PathStyle {
        match self {
            Self::Linux | Self::Macos => PathStyle::Unix,
            Self::Windows => PathStyle::Windows,
        }
    }

    pub const fn default_shell(self) -> ShellKind {
        match self {
            Self::Linux | Self::Macos => ShellKind::Sh,
            Self::Windows => ShellKind::PowerShell,
        }
    }
}

/// Path syntax rules, selectable explicitly to enable testing for other operating systems.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathStyle {
    Unix,
    Windows,
}

/// Shell family used to build arguments and quote values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellKind {
    Sh,
    PowerShell,
    Cmd,
}
