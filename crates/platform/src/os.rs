//! Tipe OS dan keluarga path/shell yang dipakai sebagai input logika lintas platform.

/// Sistem operasi yang didukung loom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

impl Os {
    /// Mengidentifikasi sistem operasi tempat proses loom sedang berjalan.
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

/// Aturan sintaks path, dapat dipilih eksplisit agar bisa diuji pada OS lain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathStyle {
    Unix,
    Windows,
}

/// Keluarga shell untuk membangun argumen dan melakukan quoting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellKind {
    Sh,
    PowerShell,
    Cmd,
}
