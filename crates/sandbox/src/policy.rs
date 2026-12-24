//! Cross-platform policies and sandbox launch preparation.

use crate::macos;
use nonius_platform::os::Os;
use nonius_protocol::Result;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::{ffi::OsString, path::Path};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SandboxPolicy {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    Full,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SandboxBackend {
    Landlock,
    Seatbelt,
    AppContainer,
    DisabledByPolicy,
}

#[derive(Clone, Debug)]
pub struct SandboxLaunch {
    #[cfg(target_os = "linux")]
    policy: SandboxPolicy,
    #[cfg(target_os = "linux")]
    network_policy: crate::NetworkPolicy,
    #[cfg(target_os = "linux")]
    workspace: PathBuf,
    backend: SandboxBackend,
    program: OsString,
    args: Vec<OsString>,
}

impl SandboxLaunch {
    pub fn prepare(
        os: Os,
        policy: SandboxPolicy,
        workspace: impl AsRef<Path>,
        program: impl AsRef<Path>,
        args: &[String],
    ) -> Result<Self> {
        Self::prepare_with_allowed_env(os, policy, workspace, program, args, &[])
    }

    pub fn prepare_with_allowed_env(
        os: Os,
        policy: SandboxPolicy,
        workspace: impl AsRef<Path>,
        program: impl AsRef<Path>,
        args: &[String],
        allowed_env: &[String],
    ) -> Result<Self> {
        Self::prepare_with_network(
            os,
            policy,
            &crate::NetworkPolicy::Deny,
            workspace,
            program,
            args,
            allowed_env,
        )
    }

    /// Prepare a sandboxed launch with an explicit [`crate::NetworkPolicy`]
    /// decoupled from filesystem [`SandboxPolicy`].
    ///
    /// Granting network access never escalates filesystem policy to `Full`.
    /// Rejects `AllowPorts` on backends that cannot enforce per-port rules.
    pub fn prepare_with_network(
        os: Os,
        policy: SandboxPolicy,
        network_policy: &crate::NetworkPolicy,
        workspace: impl AsRef<Path>,
        program: impl AsRef<Path>,
        args: &[String],
        allowed_env: &[String],
    ) -> Result<Self> {
        if policy != SandboxPolicy::Full {
            if let crate::NetworkPolicy::AllowPorts(ports) = network_policy {
                let cap = crate::NetworkCapability::for_os(os);
                if !cap.enforces_port_limits {
                    return Err(nonius_protocol::NoniusError::Config(format!(
                        "network policy AllowPorts({ports:?}) cannot be enforced on {os:?}: {}",
                        cap.summary
                    )));
                }
            }
        }
        let workspace = workspace.as_ref().to_path_buf();
        let program = program.as_ref();
        let (backend, program, args) = if policy == SandboxPolicy::Full {
            (
                SandboxBackend::DisabledByPolicy,
                program.as_os_str().to_owned(),
                args.iter().map(OsString::from).collect(),
            )
        } else {
            match os {
                Os::Linux => (
                    SandboxBackend::Landlock,
                    program.as_os_str().to_owned(),
                    args.iter().map(OsString::from).collect(),
                ),
                Os::Macos => {
                    let (program, args) =
                        macos::sandbox_exec_command(&workspace, policy, program, args)?;
                    (SandboxBackend::Seatbelt, program, args)
                }
                Os::Windows => {
                    let (program, args) = crate::windows::sandbox_command_with_env(
                        &workspace,
                        policy,
                        program,
                        args,
                        allowed_env,
                    )?;
                    (SandboxBackend::AppContainer, program, args)
                }
            }
        };

        Ok(Self {
            #[cfg(target_os = "linux")]
            policy,
            #[cfg(target_os = "linux")]
            network_policy: network_policy.clone(),
            #[cfg(target_os = "linux")]
            workspace,
            backend,
            program,
            args,
        })
    }

    pub fn backend(&self) -> SandboxBackend {
        self.backend
    }

    pub fn program(&self) -> &std::ffi::OsStr {
        &self.program
    }

    pub fn args(&self) -> &[OsString] {
        &self.args
    }

    pub fn description(&self) -> &'static str {
        match self.backend {
            SandboxBackend::Landlock => {
                "Landlock is applied on the launcher thread; the kernel rejects execution if the requirements are not met"
            }
            SandboxBackend::Seatbelt => {
                "Seatbelt via sandbox-exec; this utility is deprecated by Apple"
            }
            SandboxBackend::AppContainer => {
                "Windows AppContainer with filesystem grants and no network capabilities"
            }
            SandboxBackend::DisabledByPolicy => "sandboxing is disabled by the full policy",
        }
    }

    pub fn run<T, F>(self, action: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        match self.backend {
            SandboxBackend::Landlock => {
                #[cfg(target_os = "linux")]
                {
                    crate::linux::run_in_restricted_thread_with_network(
                        self.policy,
                        &self.network_policy,
                        &self.workspace,
                        action,
                    )
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = action;
                    Err(nonius_protocol::NoniusError::Internal(
                        "Landlock can only run on Linux".into(),
                    ))
                }
            }

            SandboxBackend::Seatbelt
            | SandboxBackend::AppContainer
            | SandboxBackend::DisabledByPolicy => {
                if self.backend == SandboxBackend::AppContainer && !cfg!(windows) {
                    return Err(nonius_protocol::NoniusError::Internal(
                        "AppContainer requires Windows".into(),
                    ));
                }
                action()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepares_the_matching_backend_for_each_supported_os() {
        let args = ["-c".into(), "echo safe".into()];
        let linux = SandboxLaunch::prepare(
            Os::Linux,
            SandboxPolicy::WorkspaceWrite,
            "/workspace",
            "/bin/sh",
            &args,
        )
        .unwrap();
        assert_eq!(linux.backend(), SandboxBackend::Landlock);
        assert_eq!(linux.program().to_string_lossy(), "/bin/sh");

        let macos = SandboxLaunch::prepare(
            Os::Macos,
            SandboxPolicy::WorkspaceWrite,
            "/workspace",
            "/bin/sh",
            &args,
        )
        .unwrap();
        assert_eq!(macos.backend(), SandboxBackend::Seatbelt);
        assert_eq!(macos.program().to_string_lossy(), "sandbox-exec");

        let windows = SandboxLaunch::prepare(
            Os::Windows,
            SandboxPolicy::WorkspaceWrite,
            r"C:\workspace",
            r"C:\Windows\System32\cmd.exe",
            &args,
        )
        .unwrap();
        assert_eq!(windows.backend(), SandboxBackend::AppContainer);
        assert_eq!(
            windows.program(),
            std::env::current_exe().unwrap().as_os_str()
        );
        assert_eq!(windows.args()[0], "--nonius-windows-sandbox-worker");
        assert_eq!(windows.args()[1], "rw");
        assert_eq!(windows.args()[2], r"C:\workspace");
        assert_eq!(windows.args()[3], r"C:\Windows\System32\cmd.exe");
        assert_eq!(windows.args()[4..], args.map(OsString::from));
    }

    #[test]
    fn full_policy_does_not_wrap_the_command() {
        let launch = SandboxLaunch::prepare(
            Os::Macos,
            SandboxPolicy::Full,
            "/workspace",
            "/bin/sh",
            &["-c".into(), "echo safe".into()],
        )
        .unwrap();
        assert_eq!(launch.backend(), SandboxBackend::DisabledByPolicy);
        assert_eq!(launch.program().to_string_lossy(), "/bin/sh");
    }
}
