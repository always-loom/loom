//! Policy evaluation, one-time approval, and session-wide approval.

use nonius_platform::os::Os;
use nonius_protocol::{op::Approval, NoniusError, Result};
use nonius_sandbox::{CommandDecision, ExecPolicy, NetworkPolicy, SandboxPolicy};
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
    network_policy: NetworkPolicy,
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
            network_policy: NetworkPolicy::Deny,
            workspace: workspace.into(),
            os,
            exec_policy: ExecPolicy::default(),
            once: Arc::default(),
            session: Arc::default(),
        }
    }

    /// Set the explicit network policy without changing filesystem [`SandboxPolicy`].
    pub fn with_network_policy(mut self, network_policy: NetworkPolicy) -> Self {
        self.network_policy = network_policy;
        self
    }

    pub fn network_policy(&self) -> &NetworkPolicy {
        &self.network_policy
    }

    /// Build a normalized permission request for a network target and optional port.
    pub fn network_request(
        tool: impl Into<String>,
        resource: impl AsRef<str>,
        port: Option<u16>,
    ) -> PermissionRequest {
        let host = resource.as_ref().trim();
        let scoped = match port {
            Some(p) => format!("{host}:{p}"),
            None => host.to_owned(),
        };
        PermissionRequest {
            tool: tool.into(),
            action: PermissionAction::Network,
            resource: scoped,
        }
    }

    /// Evaluate a decoupled network request (e.g. `npm install` or `cargo fetch`).
    ///
    /// Granting network access here never escalates filesystem `SandboxPolicy` to `Full`.
    /// Out-of-list ports still honor an explicit one-time grant via [`Self::resolve`].
    pub fn check_network(
        &self,
        tool: &str,
        resource: &str,
        port: Option<u16>,
    ) -> PermissionOutcome {
        let request = Self::network_request(tool, resource, port);
        match &self.network_policy {
            NetworkPolicy::AllowSession => return PermissionOutcome::Allowed,
            NetworkPolicy::AllowPorts(ports) => {
                if let Some(p) = port {
                    if ports.contains(&p) {
                        return PermissionOutcome::Allowed;
                    }
                    // Still allow an explicit one-time approval for this exact host+port.
                    if let PermissionOutcome::Allowed = self.check(&request) {
                        return PermissionOutcome::Allowed;
                    }
                    return PermissionOutcome::RequiresApproval(format!(
                        "network access to {resource}:{p} is outside allowed ports {ports:?} (filesystem policy remains {:?})",
                        self.policy
                    ));
                }
            }
            NetworkPolicy::Deny | NetworkPolicy::AllowOnce => {}
        }
        self.check(&request)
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
                    if request.action == PermissionAction::Write {
                        self.invalidate_session_shell_approvals_for(Path::new(&request.resource));
                    }
                    return PermissionOutcome::Allowed;
                }
                let allowed = match self.once.lock() {
                    Ok(mut approvals) => approvals.remove(&key),
                    Err(_) => {
                        return PermissionOutcome::Denied(
                            "one-time approval storage is unavailable".into(),
                        )
                    }
                };
                if allowed {
                    if request.action == PermissionAction::Write {
                        self.invalidate_session_shell_approvals_for(Path::new(&request.resource));
                    }
                    PermissionOutcome::Allowed
                } else {
                    PermissionOutcome::RequiresApproval(reason)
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
        if request.action == PermissionAction::Network
            && decision == Approval::AllowForSession
            && self.network_policy != NetworkPolicy::AllowSession
        {
            return PermissionOutcome::Denied(
                "network access can only be approved for one call unless network policy allows session grants".into(),
            );
        }
        let key = self.approval_key(request);
        let approvals = if decision == Approval::AllowForSession {
            &self.session
        } else {
            &self.once
        };
        let result = match approvals.lock() {
            Ok(mut approvals) => {
                approvals.insert(key);
                PermissionOutcome::Allowed
            }
            Err(_) => PermissionOutcome::Denied(format!("could not store approval: {reason}")),
        };
        if result == PermissionOutcome::Allowed && request.action == PermissionAction::Write {
            self.invalidate_session_shell_approvals_for(Path::new(&request.resource));
        }
        result
    }

    pub fn invalidate_session_shell_approvals(&self) {
        if let Ok(mut approvals) = self.session.lock() {
            approvals.retain(|request| request.action != PermissionAction::Execute);
        }
    }

    pub fn invalidate_session_shell_approvals_for(&self, path: &Path) {
        let ignore_case = matches!(self.os, Os::Windows | Os::Macos);
        if let Ok(mut approvals) = self.session.lock() {
            approvals.retain(|request| {
                request.action != PermissionAction::Execute
                    || !command_references_path(
                        &request.resource,
                        path,
                        &self.workspace,
                        ignore_case,
                    )
            });
        }
    }

    /// Check write rules for the hunk selection approved by the user.
    /// This selection does not grant general access to the path.
    pub fn authorize_selected_hunks(&self, request: &PermissionRequest) -> Result<()> {
        let reason = match self.evaluate_base(request) {
            PermissionOutcome::Denied(reason) => reason,
            _ if request.action == PermissionAction::Write => {
                self.invalidate_session_shell_approvals_for(Path::new(&request.resource));
                return Ok(());
            }
            _ => "hunk approval is only valid for file changes".into(),
        };
        Err(NoniusError::Tool {
            name: request.tool.clone(),
            message: format!("access denied: {reason}"),
        })
    }

    pub fn authorize(&self, request: &PermissionRequest) -> Result<()> {
        match self.check(request) {
            PermissionOutcome::Allowed => Ok(()),
            PermissionOutcome::RequiresApproval(reason) => Err(NoniusError::Tool {
                name: request.tool.clone(),
                message: format!("approval required: {reason}"),
            }),
            PermissionOutcome::Denied(reason) => Err(NoniusError::Tool {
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
            return nonius_sandbox::windows::path_is_within(&self.workspace, candidate);
        }
        let (Some(workspace), Some(candidate)) = (
            canonical_or_normalized(&self.workspace),
            canonical_or_normalized(candidate),
        ) else {
            return false;
        };
        let ignore_case = self.os == Os::Macos;
        let mut root = workspace.components();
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

fn canonical_or_normalized(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Some(canonical);
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => return None,
            std::path::Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    Some(normalized)
}

fn command_references_path(
    command: &str,
    path: &Path,
    workspace: &Path,
    ignore_case: bool,
) -> bool {
    let normalize = |value: &str| {
        let value = value.replace('\\', "/");
        if ignore_case {
            value.to_ascii_lowercase()
        } else {
            value
        }
    };
    let full_raw = path.to_string_lossy();
    let full = normalize(&full_raw);
    let relative = path
        .strip_prefix(workspace)
        .ok()
        .map(|rel| normalize(&rel.to_string_lossy()));
    let basename = path
        .file_name()
        .map(|name| normalize(&name.to_string_lossy()));

    command
        .split(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>' | '\'' | '"' | '='
                )
        })
        .filter(|token| !token.is_empty())
        .any(|raw_token| {
            let token = normalize(raw_token);
            let stripped = token.strip_prefix("./").unwrap_or(&token);
            if token == full || stripped == full {
                return true;
            }
            if relative
                .as_deref()
                .is_some_and(|rel| !rel.is_empty() && stripped == rel)
            {
                return true;
            }
            !stripped.contains('/')
                && basename
                    .as_deref()
                    .is_some_and(|name| !name.is_empty() && stripped == name)
        })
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

    #[test]
    fn allow_for_session_shell_invalidated_only_for_modified_script() {
        let manager = manager(SandboxPolicy::WorkspaceWrite, Os::Linux);
        let script_req = PermissionRequest::command("shell", "bash ./script.sh");
        let other_req = PermissionRequest::command("shell", "bash ./other.sh");
        let cargo_req = PermissionRequest::command("shell", "cargo test");
        for req in [&script_req, &other_req, &cargo_req] {
            assert_eq!(
                manager.resolve(req, Approval::AllowForSession),
                PermissionOutcome::Allowed
            );
            assert_eq!(manager.check(req), PermissionOutcome::Allowed);
        }

        let write_req = PermissionRequest::file(
            "write",
            PermissionAction::Write,
            Path::new("/workspace/project/script.sh"),
        );
        assert_eq!(
            manager.resolve(&write_req, Approval::Allow),
            PermissionOutcome::Allowed
        );
        assert!(matches!(
            manager.check(&script_req),
            PermissionOutcome::RequiresApproval(_)
        ));
        assert_eq!(manager.check(&other_req), PermissionOutcome::Allowed);
        assert_eq!(manager.check(&cargo_req), PermissionOutcome::Allowed);
    }

    #[test]
    fn within_workspace_canonicalizes_and_rejects_traversal() {
        let manager = manager(SandboxPolicy::WorkspaceWrite, Os::Linux);
        assert!(matches!(
            manager.check(&PermissionRequest::file(
                "read",
                PermissionAction::Read,
                Path::new("/workspace/project/../other/secret")
            )),
            PermissionOutcome::Denied(_)
        ));
        assert_eq!(
            manager.check(&PermissionRequest::file(
                "read",
                PermissionAction::Read,
                Path::new("/workspace/project/./ok.txt")
            )),
            PermissionOutcome::Allowed
        );

        #[cfg(unix)]
        {
            let base = std::env::temp_dir().join(format!(
                "nonius-perm-test-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let workspace = base.join("ws");
            let outside = base.join("outside");
            std::fs::create_dir_all(&workspace).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            let secret = outside.join("secret.txt");
            std::fs::write(&secret, "secret").unwrap();
            let link = workspace.join("escape.txt");
            std::os::unix::fs::symlink(&secret, &link).unwrap();

            let real_manager =
                PermissionManager::new(SandboxPolicy::WorkspaceWrite, &workspace, Os::Linux);
            let outcome = real_manager.check(&PermissionRequest::file(
                "read",
                PermissionAction::Read,
                &link,
            ));
            let _ = std::fs::remove_dir_all(&base);
            assert!(matches!(outcome, PermissionOutcome::Denied(_)));
        }
    }

    #[test]
    fn decoupled_network_policy_never_escalates_filesystem_sandbox() {
        let manager = PermissionManager::new(SandboxPolicy::WorkspaceWrite, "/ws", Os::Linux);
        assert_eq!(manager.network_policy(), &NetworkPolicy::Deny);
        assert!(matches!(
            manager.check_network("shell", "registry.npmjs.org", Some(443)),
            PermissionOutcome::RequiresApproval(_)
        ));
        assert_eq!(manager.policy(), SandboxPolicy::WorkspaceWrite);

        let port_mgr = PermissionManager::new(SandboxPolicy::WorkspaceWrite, "/ws", Os::Linux)
            .with_network_policy(NetworkPolicy::AllowPorts(vec![443]));
        assert_eq!(
            port_mgr.check_network("shell", "crates.io", Some(443)),
            PermissionOutcome::Allowed
        );
        assert!(matches!(
            port_mgr.check_network("shell", "example.com", Some(22)),
            PermissionOutcome::RequiresApproval(_)
        ));
        assert_eq!(port_mgr.policy(), SandboxPolicy::WorkspaceWrite);

        let req = PermissionManager::network_request("shell", "registry.npmjs.org", Some(443));
        assert_eq!(
            manager.resolve(&req, Approval::Allow),
            PermissionOutcome::Allowed
        );
        assert_eq!(
            manager.check_network("shell", "registry.npmjs.org", Some(443)),
            PermissionOutcome::Allowed
        );
        // Single-use grant consumed; next call requires approval again.
        assert!(matches!(
            manager.check_network("shell", "registry.npmjs.org", Some(443)),
            PermissionOutcome::RequiresApproval(_)
        ));
        // Out-of-list port honors explicit one-time grant for that exact host+port.
        let port22 = PermissionManager::network_request("shell", "example.com", Some(22));
        assert_eq!(
            port_mgr.resolve(&port22, Approval::Allow),
            PermissionOutcome::Allowed
        );
        assert_eq!(
            port_mgr.check_network("shell", "example.com", Some(22)),
            PermissionOutcome::Allowed
        );
        // Different port still requires approval.
        assert!(matches!(
            port_mgr.check_network("shell", "example.com", Some(2222)),
            PermissionOutcome::RequiresApproval(_)
        ));
        assert_eq!(
            manager.resolve(&req, Approval::Deny),
            PermissionOutcome::Denied("approval denied".into())
        );
    }
}
