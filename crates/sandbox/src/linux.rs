//! Apply Landlock on a dedicated launcher thread.

use crate::policy::SandboxPolicy;
use landlock::{
    Access, AccessFs, AccessNet, CompatLevel, Compatible, PathBeneath, PathFd, RestrictionStatus,
    Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, ABI,
};
use loom_protocol::{LoomError, Result};
use std::{path::Path, thread};

pub fn run_in_restricted_thread<T, F>(
    policy: SandboxPolicy,
    workspace: &Path,
    action: F,
) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    if policy == SandboxPolicy::Full {
        return action();
    }

    let workspace = workspace.to_path_buf();
    thread::Builder::new()
        .name("loom-landlock-launcher".into())
        .spawn(move || {
            apply(policy, &workspace)?;
            action()
        })
        .map_err(|error| {
            LoomError::Internal(format!("failed to create Landlock launcher: {error}"))
        })?
        .join()
        .map_err(|_| LoomError::Internal("Landlock launcher stopped unexpectedly".into()))?
}

pub fn apply(policy: SandboxPolicy, workspace: &Path) -> Result<RestrictionStatus> {
    if policy == SandboxPolicy::Full {
        return Err(LoomError::Tool {
            name: "sandbox".into(),
            message: "Landlock is not applied for the full policy".into(),
        });
    }

    let fs_access = AccessFs::from_all(ABI::V10);
    let net_access = AccessNet::from_all(ABI::V10);
    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(fs_access)
        .and_then(|ruleset| ruleset.handle_access(net_access))
        .and_then(|ruleset| ruleset.create())
        .map_err(|error| LoomError::Tool {
            name: "sandbox".into(),
            message: format!("kernel does not support all required Landlock rules: {error}"),
        })?;

    ruleset = ruleset
        .add_rule(PathBeneath::new(
            PathFd::new(Path::new("/")).map_err(|error| LoomError::Tool {
                name: "sandbox".into(),
                message: format!("failed to open filesystem root for Landlock: {error}"),
            })?,
            AccessFs::from_read(ABI::V10),
        ))
        .map_err(|error| LoomError::Tool {
            name: "sandbox".into(),
            message: format!("failed to add Landlock read rule: {error}"),
        })?;

    if policy == SandboxPolicy::WorkspaceWrite {
        ruleset = ruleset
            .add_rule(PathBeneath::new(
                PathFd::new(workspace).map_err(|error| LoomError::Tool {
                    name: "sandbox".into(),
                    message: format!("failed to open workspace for Landlock: {error}"),
                })?,
                fs_access,
            ))
            .map_err(|error| LoomError::Tool {
                name: "sandbox".into(),
                message: format!("failed to add Landlock workspace rule: {error}"),
            })?;
    }

    let status = ruleset.restrict_self().map_err(|error| LoomError::Tool {
        name: "sandbox".into(),
        message: format!("Landlock failed to restrict the process: {error}"),
    })?;
    if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
        return Err(LoomError::Tool {
            name: "sandbox".into(),
            message: "Landlock is only partially active; the shell was not started".into(),
        });
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::SandboxPolicy;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "loom-landlock-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn skip_if_landlock_unavailable(policy: SandboxPolicy, workspace: &Path) -> bool {
        let result = run_in_restricted_thread(policy, workspace, || Ok::<_, LoomError>(()));
        if result.is_err() {
            eprintln!(
                "skipping: runner does not provide the Landlock rights required by {policy:?}"
            );
            return true;
        }
        false
    }

    #[test]
    fn workspace_write_is_allowed_but_outside_write_is_denied() {
        let workspace = TempDir::new();
        if skip_if_landlock_unavailable(SandboxPolicy::WorkspaceWrite, &workspace.0) {
            return;
        }
        let outside = TempDir::new();
        let in_workspace = workspace.0.join("allowed.txt");
        let outside_file = outside.0.join("denied.txt");
        let result =
            run_in_restricted_thread(SandboxPolicy::WorkspaceWrite, &workspace.0, move || {
                fs::write(&in_workspace, "allowed").map_err(|error| LoomError::Tool {
                    name: "test".into(),
                    message: error.to_string(),
                })?;
                let error = fs::write(&outside_file, "denied").unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                Ok(())
            });
        assert!(result.is_ok());
        assert!(workspace.0.join("allowed.txt").exists());
        assert!(!outside.0.join("denied.txt").exists());
    }

    #[test]
    fn read_only_denies_workspace_writes() {
        let workspace = TempDir::new();
        if skip_if_landlock_unavailable(SandboxPolicy::ReadOnly, &workspace.0) {
            return;
        }
        let file = workspace.0.join("denied.txt");
        let result = run_in_restricted_thread(SandboxPolicy::ReadOnly, &workspace.0, move || {
            let error = fs::write(&file, "denied").unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
            Ok(())
        });
        assert!(result.is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_symlink_cannot_grant_writes_outside_the_root() {
        use std::os::unix::fs::symlink;

        let workspace = TempDir::new();
        if skip_if_landlock_unavailable(SandboxPolicy::WorkspaceWrite, &workspace.0) {
            return;
        }
        let outside = TempDir::new();
        let link = workspace.0.join("outside-link");
        symlink(&outside.0, &link).unwrap();
        let target = link.join("denied.txt");
        let result =
            run_in_restricted_thread(SandboxPolicy::WorkspaceWrite, &workspace.0, move || {
                let error = fs::write(target, "denied").unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                Ok(())
            });
        assert!(result.is_ok());
        assert!(!outside.0.join("denied.txt").exists());
    }

    #[test]
    fn workspace_policy_denies_network_connects() {
        use std::net::{TcpListener, TcpStream};

        let workspace = TempDir::new();
        if skip_if_landlock_unavailable(SandboxPolicy::WorkspaceWrite, &workspace.0) {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let result =
            run_in_restricted_thread(SandboxPolicy::WorkspaceWrite, &workspace.0, move || {
                let error = TcpStream::connect(address).unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                Ok(())
            });
        assert!(result.is_ok());
    }
}
