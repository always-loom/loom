//! Kebijakan lintas platform dan persiapan peluncuran sandbox.

use crate::macos;
use loom_platform::os::Os;
use loom_protocol::Result;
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
    PathPolicyOnly,
    DisabledByPolicy,
}

#[derive(Clone, Debug)]
pub struct SandboxLaunch {
    #[cfg(target_os = "linux")]
    policy: SandboxPolicy,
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
                Os::Windows => (
                    SandboxBackend::PathPolicyOnly,
                    program.as_os_str().to_owned(),
                    args.iter().map(OsString::from).collect(),
                ),
            }
        };

        Ok(Self {
            #[cfg(target_os = "linux")]
            policy,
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
                "Landlock diterapkan pada thread launcher; kernel yang tidak memenuhi aturan akan menolak eksekusi"
            }
            SandboxBackend::Seatbelt => {
                "Seatbelt melalui sandbox-exec; utilitas ini deprecated oleh Apple"
            }
            SandboxBackend::PathPolicyOnly => {
                "hanya kebijakan path; sandbox OS tidak tersedia dan shell tetap memerlukan approval"
            }
            SandboxBackend::DisabledByPolicy => "sandbox dinonaktifkan oleh kebijakan full",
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
                    crate::linux::run_in_restricted_thread(self.policy, &self.workspace, action)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = action;
                    Err(loom_protocol::LoomError::Internal(
                        "Landlock hanya dapat dijalankan pada Linux".into(),
                    ))
                }
            }

            SandboxBackend::Seatbelt
            | SandboxBackend::PathPolicyOnly
            | SandboxBackend::DisabledByPolicy => action(),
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
        assert_eq!(windows.backend(), SandboxBackend::PathPolicyOnly);
        assert_eq!(
            windows.program().to_string_lossy(),
            r"C:\Windows\System32\cmd.exe"
        );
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
