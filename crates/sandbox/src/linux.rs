//! Apply Landlock on a dedicated launcher thread.

use crate::{network::NetworkPolicy, policy::SandboxPolicy};
use landlock::{
    Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, PathBeneath, PathFd,
    RestrictionStatus, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, ABI,
};
use nonius_protocol::{NoniusError, Result};
use std::{
    path::{Path, PathBuf},
    thread,
};

const MINIMAL_READ_PATHS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/lib32",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/passwd",
    "/etc/group",
    "/etc/localtime",
    "/dev/null",
    "/dev/urandom",
    "/dev/zero",
    "/proc/self",
];

const TOOL_CACHE_VARS: &[&str] = &["CARGO_HOME", "RUSTUP_HOME", "NVM_DIR", "PYENV_ROOT"];

const SENSITIVE_HOME_DIRS: &[&str] = &[".ssh", ".aws", ".nonius", ".gnupg", ".config/gcloud"];

fn is_sensitive_path(path: &Path, home: Option<&Path>) -> bool {
    if path == Path::new("/") {
        return true;
    }
    let Some(home) = home else {
        return false;
    };
    if path == home {
        return true;
    }
    SENSITIVE_HOME_DIRS
        .iter()
        .any(|dir| path.starts_with(home.join(dir)))
}

fn read_allowlist(home: Option<&Path>, env_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = MINIMAL_READ_PATHS.iter().map(PathBuf::from).collect();
    for dir in env_dirs {
        if dir.as_os_str().is_empty() || is_sensitive_path(dir, home) {
            continue;
        }
        let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        let resolved_home =
            home.map(|h| std::fs::canonicalize(h).unwrap_or_else(|_| h.to_path_buf()));
        if is_sensitive_path(&resolved, resolved_home.as_deref()) {
            continue;
        }
        paths.push(dir.clone());
    }
    paths
}

fn add_read_if_exists(
    ruleset: landlock::RulesetCreated,
    path: &Path,
    abi: ABI,
) -> Result<landlock::RulesetCreated> {
    let Ok(metadata) = std::fs::metadata(path) else {
        return Ok(ruleset);
    };
    let read_access = AccessFs::from_read(abi);
    let access = if metadata.is_dir() {
        read_access
    } else {
        read_access & AccessFs::from_file(abi)
    };
    ruleset
        .add_rule(PathBeneath::new(
            PathFd::new(path).map_err(|error| NoniusError::Tool {
                name: "sandbox".into(),
                message: format!("failed to open {} for Landlock: {error}", path.display()),
            })?,
            access,
        ))
        .map_err(|error| NoniusError::Tool {
            name: "sandbox".into(),
            message: format!(
                "failed to add Landlock read rule for {}: {error}",
                path.display()
            ),
        })
}

pub fn run_in_restricted_thread<T, F>(
    policy: SandboxPolicy,
    workspace: &Path,
    action: F,
) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    run_in_restricted_thread_with_network(policy, &NetworkPolicy::Deny, workspace, action)
}

/// Run `action` on a dedicated launcher thread with both filesystem
/// [`SandboxPolicy`] and decoupled [`NetworkPolicy`] enforced via Landlock.
pub fn run_in_restricted_thread_with_network<T, F>(
    policy: SandboxPolicy,
    network_policy: &NetworkPolicy,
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
    let network_policy = network_policy.clone();
    thread::Builder::new()
        .name("nonius-landlock-launcher".into())
        .spawn(move || {
            apply_with_network(policy, &network_policy, &workspace)?;
            action()
        })
        .map_err(|error| {
            NoniusError::Internal(format!("failed to create Landlock launcher: {error}"))
        })?
        .join()
        .map_err(|_| NoniusError::Internal("Landlock launcher stopped unexpectedly".into()))?
}

const SUPPORTED_ABIS: [ABI; 10] = [
    ABI::V10,
    ABI::V9,
    ABI::V8,
    ABI::V7,
    ABI::V6,
    ABI::V5,
    ABI::V4,
    ABI::V3,
    ABI::V2,
    ABI::V1,
];

fn abi_supports_network(abi: ABI) -> bool {
    !AccessNet::from_all(abi).is_empty()
}

/// Return a human-readable summary of the highest supported Landlock ABI and
/// its exact network rule scope (R5-03):
/// - ABI V10+: TCP + UDP rules
/// - ABI V4-V9: TCP rules only (UDP unrestricted)
/// - ABI V1-V3: filesystem isolation only (no network rules)
pub fn capability_summary() -> String {
    match negotiate_ruleset() {
        Ok((abi, _)) if abi >= ABI::V10 => {
            format!("Landlock ABI {abi:?} (filesystem + TCP+UDP rules)")
        }
        Ok((abi, _)) if abi_supports_network(abi) => {
            format!("Landlock ABI {abi:?} (filesystem + TCP-only rules; UDP unrestricted on ABIs < V10)")
        }
        Ok((abi, _)) => format!(
            "Landlock ABI {abi:?} (filesystem isolation only; TCP/network rules unavailable on this kernel)"
        ),
        Err(error) => format!("Landlock unavailable: {error}"),
    }
}

/// Whether the running kernel supports Landlock TCP/network rules.
pub fn network_restriction_supported() -> bool {
    negotiate_ruleset().is_ok_and(|(abi, _)| abi_supports_network(abi))
}

fn check_network_downgrade(policy: SandboxPolicy, abi: ABI, allow_downgrade: bool) -> Result<()> {
    if policy == SandboxPolicy::Full || abi_supports_network(abi) || allow_downgrade {
        return Ok(());
    }
    Err(NoniusError::Tool {
        name: "sandbox".into(),
        message: format!(
            "Landlock ABI {abi:?} lacks TCP/network rules; refusing silent downgrade under {policy:?} policy (set NONIUS_ALLOW_LANDLOCK_NO_NETWORK=1 to explicitly allow filesystem-only isolation)"
        ),
    })
}

fn negotiate_ruleset_for(
    network_policy: &NetworkPolicy,
) -> Result<(ABI, landlock::RulesetCreated)> {
    let restrict_network = matches!(
        network_policy,
        NetworkPolicy::Deny | NetworkPolicy::AllowPorts(_)
    );
    let mut last_error = None;
    for abi in SUPPORTED_ABIS {
        let fs_access = AccessFs::from_all(abi);
        let ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(fs_access)
            .and_then(|ruleset| {
                if restrict_network && abi_supports_network(abi) {
                    ruleset.handle_access(AccessNet::from_all(abi))
                } else {
                    Ok(ruleset)
                }
            })
            .and_then(|ruleset| ruleset.create());
        match ruleset {
            Ok(created) => return Ok((abi, created)),
            Err(error) => last_error = Some(error),
        }
    }
    Err(NoniusError::Tool {
        name: "sandbox".into(),
        message: format!(
            "kernel does not support any usable Landlock ABI: {}",
            last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "none".into())
        ),
    })
}

fn negotiate_ruleset() -> Result<(ABI, landlock::RulesetCreated)> {
    negotiate_ruleset_for(&NetworkPolicy::Deny)
}

pub fn apply(policy: SandboxPolicy, workspace: &Path) -> Result<RestrictionStatus> {
    apply_with_network(policy, &NetworkPolicy::Deny, workspace)
}

/// Apply filesystem [`SandboxPolicy`] and decoupled [`NetworkPolicy`] via Landlock.
pub fn apply_with_network(
    policy: SandboxPolicy,
    network_policy: &NetworkPolicy,
    workspace: &Path,
) -> Result<RestrictionStatus> {
    if policy == SandboxPolicy::Full {
        return Err(NoniusError::Tool {
            name: "sandbox".into(),
            message: "Landlock is not applied for the full policy".into(),
        });
    }

    let (abi, mut ruleset) = negotiate_ruleset_for(network_policy)?;
    let allow_downgrade = std::env::var("NONIUS_ALLOW_LANDLOCK_NO_NETWORK").as_deref() == Ok("1");
    if matches!(network_policy, NetworkPolicy::AllowPorts(_)) && !abi_supports_network(abi) {
        return Err(NoniusError::Tool {
            name: "sandbox".into(),
            message: format!(
                "Landlock ABI {abi:?} lacks TCP/network rules required for AllowPorts"
            ),
        });
    }
    if matches!(network_policy, NetworkPolicy::Deny) {
        check_network_downgrade(policy, abi, allow_downgrade)?;
    }
    if !abi_supports_network(abi) {
        eprintln!(
            "warning: Landlock ABI {abi:?} (filesystem isolation only; TCP/network rules explicitly downgraded)"
        );
    }
    if let NetworkPolicy::AllowPorts(ports) = network_policy {
        for &port in ports {
            ruleset = ruleset
                .add_rule(NetPort::new(port, AccessNet::ConnectTcp))
                .map_err(|error| NoniusError::Tool {
                    name: "sandbox".into(),
                    message: format!("failed to add Landlock TCP port rule for {port}: {error}"),
                })?;
        }
    }

    let home = std::env::var_os("HOME").map(PathBuf::from);
    let env_dirs: Vec<PathBuf> = TOOL_CACHE_VARS
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    for path in read_allowlist(home.as_deref(), &env_dirs) {
        ruleset = add_read_if_exists(ruleset, &path, abi)?;
    }

    let workspace_access = if policy == SandboxPolicy::WorkspaceWrite {
        AccessFs::from_all(abi)
    } else {
        AccessFs::from_read(abi)
    };
    ruleset = ruleset
        .add_rule(PathBeneath::new(
            PathFd::new(workspace).map_err(|error| NoniusError::Tool {
                name: "sandbox".into(),
                message: format!("failed to open workspace for Landlock: {error}"),
            })?,
            workspace_access,
        ))
        .map_err(|error| NoniusError::Tool {
            name: "sandbox".into(),
            message: format!("failed to add Landlock workspace rule: {error}"),
        })?;

    let status = ruleset.restrict_self().map_err(|error| NoniusError::Tool {
        name: "sandbox".into(),
        message: format!("Landlock failed to restrict the process: {error}"),
    })?;
    if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
        return Err(NoniusError::Tool {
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
                "nonius-landlock-{}-{}",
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
        let result = run_in_restricted_thread(policy, workspace, || Ok::<_, NoniusError>(()));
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
                fs::write(&in_workspace, "allowed").map_err(|error| NoniusError::Tool {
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

    #[test]
    fn minimal_read_allowlist_excludes_home_and_root() {
        let home = PathBuf::from("/home/alice");
        let env_dirs = vec![
            PathBuf::from("/"),
            home.clone(),
            home.join(".ssh"),
            home.join(".aws"),
            home.join(".nonius"),
            home.join(".gnupg"),
            home.join(".config/gcloud"),
            home.join(".cargo"),
        ];
        let allowed = read_allowlist(Some(&home), &env_dirs);
        assert!(!allowed.contains(&PathBuf::from("/")));
        assert!(!allowed.contains(&home));
        for dir in SENSITIVE_HOME_DIRS {
            assert!(!allowed.contains(&home.join(dir)), "must exclude {dir}");
        }
        assert!(allowed.contains(&home.join(".cargo")));
        assert!(allowed.contains(&PathBuf::from("/usr")));
        assert!(allowed.contains(&PathBuf::from("/dev/null")));
    }

    #[test]
    fn negotiated_abis_ordered_descending() {
        for pair in SUPPORTED_ABIS.windows(2) {
            assert!(pair[0] > pair[1]);
        }
        assert_eq!(SUPPORTED_ABIS[0], ABI::V10);
        assert_eq!(SUPPORTED_ABIS[SUPPORTED_ABIS.len() - 1], ABI::V1);
        assert!(!abi_supports_network(ABI::V1));
        assert!(!abi_supports_network(ABI::V3));
        assert!(abi_supports_network(ABI::V4));
        assert!(abi_supports_network(ABI::V10));
    }

    #[test]
    fn capability_summary_reports_accurate_network_status() {
        let summary = capability_summary();
        assert!(summary.contains("Landlock"));
        if network_restriction_supported() {
            assert!(
                summary.contains("TCP+UDP rules") || summary.contains("TCP-only rules"),
                "unexpected summary: {summary}"
            );
        } else {
            assert!(
                summary.contains("TCP/network rules unavailable")
                    || summary.contains("Landlock unavailable"),
                "unexpected summary: {summary}"
            );
        }
    }

    #[test]
    fn network_downgrade_fails_closed_unless_explicitly_approved() {
        assert!(check_network_downgrade(SandboxPolicy::WorkspaceWrite, ABI::V1, false).is_err());
        assert!(check_network_downgrade(SandboxPolicy::ReadOnly, ABI::V3, false).is_err());
        assert!(check_network_downgrade(SandboxPolicy::WorkspaceWrite, ABI::V1, true).is_ok());
        assert!(check_network_downgrade(SandboxPolicy::WorkspaceWrite, ABI::V4, false).is_ok());
        assert!(check_network_downgrade(SandboxPolicy::Full, ABI::V1, false).is_ok());
    }

    #[test]
    fn allow_ports_permits_target_tcp_without_escalating_filesystem_sandbox() {
        let workspace = TempDir::new();
        let outside = TempDir::new();
        if skip_if_landlock_unavailable(SandboxPolicy::WorkspaceWrite, &workspace.0) {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let allowed_port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let accept_thread = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if listener.accept().is_ok() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });

        let outside_file = outside.0.join("blocked.txt");
        let denied_outcome = run_in_restricted_thread_with_network(
            SandboxPolicy::WorkspaceWrite,
            &NetworkPolicy::Deny,
            &workspace.0,
            move || Ok(std::net::TcpStream::connect(("127.0.0.1", allowed_port)).is_ok()),
        )
        .unwrap();
        assert!(!denied_outcome, "Deny must block TCP connect");

        let allowed_outcome = run_in_restricted_thread_with_network(
            SandboxPolicy::WorkspaceWrite,
            &NetworkPolicy::AllowPorts(vec![allowed_port]),
            &workspace.0,
            move || {
                let connected = std::net::TcpStream::connect(("127.0.0.1", allowed_port)).is_ok();
                let wrote_outside = fs::write(&outside_file, "escape").is_ok();
                Ok((connected, wrote_outside))
            },
        )
        .unwrap();
        let _ = accept_thread.join();
        assert!(allowed_outcome.0, "AllowPorts must permit listed TCP port");
        assert!(
            !allowed_outcome.1,
            "AllowPorts must NOT escalate filesystem sandbox to Full"
        );
    }
}
