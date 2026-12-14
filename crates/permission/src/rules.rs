//! Policy evaluation, one-time approval, and session-wide approval.

use loom_platform::os::Os;
use loom_protocol::{op::Approval, LoomError, Result};
use loom_sandbox::{CommandDecision, ExecPolicy, SandboxPolicy};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PermissionAction {
    Read,
    Write,
    Remember,
    Execute,
    Network,
}

impl PermissionAction {
    pub fn verb(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Remember => "remember",
            Self::Execute => "run",
            Self::Network => "access the network",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PermissionRequest {
    pub tool: String,
    pub action: PermissionAction,
    pub resource: String,
}

impl PermissionRequest {
    pub fn file(tool: impl Into<String>, action: PermissionAction, path: &Path) -> Self {
        Self {
            tool: tool.into(),
            action,
            resource: path.to_string_lossy().into_owned(),
        }
    }

    pub fn command(tool: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            action: PermissionAction::Execute,
            resource: command.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PermissionOutcome {
    Allowed,
    RequiresApproval(String),
    Denied(String),
}

#[derive(Clone, Debug)]
pub struct PermissionManager {
    policy: SandboxPolicy,
    workspace: PathBuf,
    os: Os,
    exec_policy: ExecPolicy,
    once: Arc<Mutex<HashSet<PermissionRequest>>>,
    session: Arc<Mutex<HashSet<PermissionRequest>>>,
}

impl PermissionManager {
    pub fn new(policy: SandboxPolicy, workspace: impl Into<PathBuf>, os: Os) -> Self {
        Self {
            policy,
            workspace: workspace.into(),
            os,
            exec_policy: ExecPolicy::default(),
            once: Arc::default(),
            session: Arc::default(),
        }
    }

    pub fn policy(&self) -> SandboxPolicy {
        self.policy
    }

    pub fn check(&self, request: &PermissionRequest) -> PermissionOutcome {
        match self.evaluate_base(request) {
            PermissionOutcome::Allowed => PermissionOutcome::Allowed,
            PermissionOutcome::Denied(reason) => PermissionOutcome::Denied(reason),
            PermissionOutcome::RequiresApproval(reason) => {
                let key = self.approval_key(request);
                let session_approved = request.action != PermissionAction::Network
                    && match self.session.lock() {
                        Ok(approvals) => approvals.contains(&key),
                        Err(_) => {
                            return PermissionOutcome::Denied(
                                "session approval storage is unavailable".into(),
                            )
                        }
                    };
                if session_approved {
                    return PermissionOutcome::Allowed;
                }
                match self.once.lock() {
                    Ok(mut approvals) => {
                        if approvals.remove(&key) {
                            PermissionOutcome::Allowed
                        } else {
                            PermissionOutcome::RequiresApproval(reason)
                        }
                    }
                    Err(_) => {
                        PermissionOutcome::Denied("one-time approval storage is unavailable".into())
                    }
                }
            }
        }
    }

    pub fn precheck(&self, request: &PermissionRequest) -> PermissionOutcome {
        match self.evaluate_base(request) {
            PermissionOutcome::RequiresApproval(reason) => {
                let key = self.approval_key(request);
                let has_session_approval = request.action != PermissionAction::Network
                    && match self.session.lock() {
                        Ok(approvals) => approvals.contains(&key),
                        Err(_) => {
                            return PermissionOutcome::Denied(
                                "session approval storage is unavailable".into(),
                            )
                        }
                    };
                let has_one_time_approval = match self.once.lock() {
                    Ok(approvals) => approvals.contains(&key),
                    Err(_) => {
                        return PermissionOutcome::Denied(
                            "one-time approval storage is unavailable".into(),
                        )
                    }
                };
                if has_session_approval || has_one_time_approval {
                    PermissionOutcome::Allowed
                } else {
                    PermissionOutcome::RequiresApproval(reason)
                }
            }
            outcome => outcome,
        }
    }

    pub fn resolve(&self, request: &PermissionRequest, decision: Approval) -> PermissionOutcome {
        let reason = match self.evaluate_base(request) {
            PermissionOutcome::Denied(reason) => return PermissionOutcome::Denied(reason),
            PermissionOutcome::Allowed => return PermissionOutcome::Allowed,
            PermissionOutcome::RequiresApproval(reason) => reason,
        };
        if matches!(
            decision,
            Approval::Deny | Approval::TrustPath | Approval::AllowHunks(_)
        ) {
            return PermissionOutcome::Denied("approval denied".into());
        }
        if request.action == PermissionAction::Network && decision == Approval::AllowForSession {
            return PermissionOutcome::Denied(
                "network access can only be approved for one call".into(),
            );
        }
        let key = self.approval_key(request);
        let approvals = if decision == Approval::AllowForSession {
            &self.session
        } else {
            &self.once
        };
        match approvals.lock() {
            Ok(mut approvals) => {
                approvals.insert(key);
                PermissionOutcome::Allowed
            }
            Err(_) => PermissionOutcome::Denied(format!("could not store approval: {reason}")),
        }
    }

    /// Periksa aturan tulis untuk pilihan hunk yang sudah disetujui pengguna.
    /// Pilihan ini tidak menambah izin umum pada path.
    pub fn authorize_selected_hunks(&self, request: &PermissionRequest) -> Result<()> {
        let reason = match self.evaluate_base(request) {
            PermissionOutcome::Denied(reason) => reason,
            _ if request.action == PermissionAction::Write => return Ok(()),
            _ => "hunk approval is only valid for file changes".into(),
        };
        Err(LoomError::Tool {
            name: request.tool.clone(),
            message: format!("access denied: {reason}"),
        })
    }

    pub fn authorize(&self, request: &PermissionRequest) -> Result<()> {
        match self.check(request) {
            PermissionOutcome::Allowed => Ok(()),
            PermissionOutcome::RequiresApproval(reason) => Err(LoomError::Tool {
                name: request.tool.clone(),
                message: format!("approval required: {reason}"),
            }),
            PermissionOutcome::Denied(reason) => Err(LoomError::Tool {
                name: request.tool.clone(),
                message: format!("access denied: {reason}"),
            }),
        }
    }

    fn evaluate_base(&self, request: &PermissionRequest) -> PermissionOutcome {
        if request.tool.trim().is_empty() || request.resource.trim().is_empty() {
            return PermissionOutcome::Denied("permission request is incomplete".into());
        }
        match request.action {
            PermissionAction::Read => {
                if self.within_workspace(Path::new(&request.resource))
                    || self.policy == SandboxPolicy::Full
                {
                    PermissionOutcome::Allowed
                } else {
                    PermissionOutcome::Denied("read path is outside the workspace".into())
                }
            }
            PermissionAction::Write => {
                if self.policy == SandboxPolicy::ReadOnly {
                    PermissionOutcome::Denied("read-only policy denies writes".into())
                } else if !self.within_workspace(Path::new(&request.resource))
                    && self.policy != SandboxPolicy::Full
                {
                    PermissionOutcome::Denied("write path is outside the workspace".into())
                } else if self.policy == SandboxPolicy::WorkspaceWrite {
                    PermissionOutcome::RequiresApproval(format!(
                        "writing to {} requires approval",
                        request.resource
                    ))
                } else {
                    PermissionOutcome::Allowed
                }
            }
            PermissionAction::Remember => {
                if self.policy == SandboxPolicy::ReadOnly {
                    PermissionOutcome::Denied("read-only policy denies saving memory".into())
                } else {
                    PermissionOutcome::RequiresApproval(
                        "this note can be sent to the model in future sessions for this workspace"
                            .into(),
                    )
                }
            }
            PermissionAction::Execute => {
                if self.policy == SandboxPolicy::ReadOnly {
                    return PermissionOutcome::Denied(
                        "read-only policy denies shell execution".into(),
                    );
                }
                match self.exec_policy.evaluate(&request.resource) {
                    CommandDecision::Deny(reason) => {
                        return PermissionOutcome::Denied(reason);
                    }
                    CommandDecision::RequiresApproval(reason) => {
                        return PermissionOutcome::RequiresApproval(reason);
                    }
                    CommandDecision::Allow => {}
                }
                if self.policy == SandboxPolicy::WorkspaceWrite || self.os == Os::Windows {
                    PermissionOutcome::RequiresApproval("shell execution requires approval".into())
                } else {
                    PermissionOutcome::Allowed
                }
            }
            PermissionAction::Network => PermissionOutcome::RequiresApproval(format!(
                "network access requires one-call approval: {}",
                request.resource
            )),
        }
    }

    fn within_workspace(&self, candidate: &Path) -> bool {
        if self.os == Os::Windows {
            return loom_sandbox::windows::path_is_within(&self.workspace, candidate);
        }
        let ignore_case = self.os == Os::Macos;
        let mut root = self.workspace.components();
        let mut path = candidate.components();
        loop {
            match root.next() {
                Some(component) => {
                    let Some(candidate) = path.next() else {
                        return false;
                    };
                    let root = component.as_os_str().to_string_lossy();
                    let candidate = candidate.as_os_str().to_string_lossy();
                    if if ignore_case {
                        !root.eq_ignore_ascii_case(&candidate)
                    } else {
                        root != candidate
                    } {
                        return false;
                    }
                }
                None => return true,
            }
        }
    }

    fn approval_key(&self, request: &PermissionRequest) -> PermissionRequest {
        let mut key = request.clone();
        if matches!(
            request.action,
            PermissionAction::Read | PermissionAction::Write
        ) && matches!(self.os, Os::Windows | Os::Macos)
        {
            key.resource = key.resource.to_lowercase();
        }
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager(policy: SandboxPolicy, os: Os) -> PermissionManager {
        PermissionManager::new(policy, "/workspace/project", os)
    }

    #[test]
    fn read_only_denies_writes_and_shell() {
        let manager = manager(SandboxPolicy::ReadOnly, Os::Linux);
        assert!(matches!(
            manager.check(&PermissionRequest::file(
                "write",
                PermissionAction::Write,
                Path::new("/workspace/project/file")
            )),
            PermissionOutcome::Denied(_)
        ));
        assert!(matches!(
            manager.check(&PermissionRequest::command("shell", "printf safe")),
            PermissionOutcome::Denied(_)
        ));
    }

    #[test]
    fn memory_requires_approval_for_each_distinct_note_in_writable_modes() {
        let request = PermissionRequest {
            tool: "memory".into(),
            action: PermissionAction::Remember,
            resource: "Use stable Rust.".into(),
        };
        for os in [Os::Linux, Os::Macos, Os::Windows] {
            let read_only = manager(SandboxPolicy::ReadOnly, os);
            assert!(matches!(
                read_only.resolve(&request, Approval::Allow),
                PermissionOutcome::Denied(_)
            ));
            for policy in [SandboxPolicy::WorkspaceWrite, SandboxPolicy::Full] {
                let writable = manager(policy, os);
                assert!(matches!(
                    writable.precheck(&request),
                    PermissionOutcome::RequiresApproval(_)
                ));
                assert_eq!(
                    writable.resolve(&request, Approval::AllowForSession),
                    PermissionOutcome::Allowed
                );
                assert_eq!(writable.precheck(&request), PermissionOutcome::Allowed);
                let other = PermissionRequest {
                    resource: "Use nightly Rust.".into(),
                    ..request.clone()
                };
                assert!(matches!(
                    writable.precheck(&other),
                    PermissionOutcome::RequiresApproval(_)
                ));
            }
        }
    }

    #[test]
    fn workspace_write_requires_one_time_or_session_approval() {
        let manager = manager(SandboxPolicy::WorkspaceWrite, Os::Linux);
        let request = PermissionRequest::file(
            "write",
            PermissionAction::Write,
            Path::new("/workspace/project/file"),
        );
        assert!(matches!(
            manager.check(&request),
            PermissionOutcome::RequiresApproval(_)
        ));
        assert_eq!(
            manager.resolve(&request, Approval::Allow),
            PermissionOutcome::Allowed
        );
        assert_eq!(manager.check(&request), PermissionOutcome::Allowed);
        assert!(matches!(
            manager.check(&request),
            PermissionOutcome::RequiresApproval(_)
        ));
        assert_eq!(
            manager.resolve(&request, Approval::AllowForSession),
            PermissionOutcome::Allowed
        );
        assert_eq!(manager.check(&request), PermissionOutcome::Allowed);
        assert_eq!(manager.check(&request), PermissionOutcome::Allowed);
    }

    #[test]
    fn outside_paths_and_dangerous_commands_are_denied_even_after_approval() {
        let manager = manager(SandboxPolicy::WorkspaceWrite, Os::Linux);
        let outside = PermissionRequest::file(
            "write",
            PermissionAction::Write,
            Path::new("/workspace/project-old/file"),
        );
        assert!(matches!(
            manager.resolve(&outside, Approval::Allow),
            PermissionOutcome::Denied(_)
        ));
        let command = PermissionRequest::command("shell", "echo safe; rm -rf /");
        assert!(matches!(
            manager.resolve(&command, Approval::Allow),
            PermissionOutcome::Denied(_)
        ));
    }

    #[test]
    fn windows_and_macos_path_comparison_ignores_case() {
        for os in [Os::Windows, Os::Macos] {
            let manager = manager(SandboxPolicy::WorkspaceWrite, os);
            assert!(matches!(
                manager.check(&PermissionRequest::file(
                    "read",
                    PermissionAction::Read,
                    Path::new("/WORKSPACE/PROJECT/file")
                )),
                PermissionOutcome::Allowed
            ));
        }
    }

    #[test]
    fn windows_shell_always_requires_approval() {
        let manager = manager(SandboxPolicy::Full, Os::Windows);
        assert!(matches!(
            manager.check(&PermissionRequest::command("shell", "echo safe")),
            PermissionOutcome::RequiresApproval(_)
        ));
    }

    #[test]
    fn network_access_needs_a_fresh_one_call_approval() {
        let request = PermissionRequest {
            tool: "mcp__remote__search".into(),
            action: PermissionAction::Network,
            resource: "remote search payload sha256 abc".into(),
        };
        for policy in [
            SandboxPolicy::ReadOnly,
            SandboxPolicy::WorkspaceWrite,
            SandboxPolicy::Full,
        ] {
            let manager = manager(policy, Os::Linux);
            assert!(matches!(
                manager.precheck(&request),
                PermissionOutcome::RequiresApproval(_)
            ));
            assert!(matches!(
                manager.resolve(&request, Approval::AllowForSession),
                PermissionOutcome::Denied(_)
            ));
            assert_eq!(
                manager.resolve(&request, Approval::Allow),
                PermissionOutcome::Allowed
            );
            assert_eq!(manager.precheck(&request), PermissionOutcome::Allowed);
            manager.authorize(&request).unwrap();
            assert!(matches!(
                manager.precheck(&request),
                PermissionOutcome::RequiresApproval(_)
            ));
        }
    }
}
