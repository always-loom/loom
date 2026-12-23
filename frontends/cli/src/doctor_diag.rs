//! Additional security diagnostics for `nonius doctor`.

use std::path::Path;

const SENSITIVE_FILES: &[&str] = &["sessions.sqlite3", "memory.sqlite3", "audit.jsonl"];

/// Collect human-readable security diagnostic lines for `nonius doctor`.
pub fn security_diagnostics(data_home: Option<&Path>, workspace: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(workspace_trust_line(data_home, workspace));
    lines.push(isolation_backend_line());
    lines.extend(permission_lines(data_home));
    lines.push(keyring_probe_line());
    lines
}

fn workspace_trust_line(data_home: Option<&Path>, workspace: &Path) -> String {
    let env_trusted = matches!(
        std::env::var("NONIUS_TRUST_PROJECT_CONFIG").ok().as_deref(),
        Some("1") | Some("true") | Some("TRUE") | Some("yes") | Some("YES")
    );
    let file_trusted =
        data_home.is_some_and(|home| nonius_core::is_workspace_trusted(home, workspace));
    if file_trusted || env_trusted {
        let source = match (file_trusted, env_trusted) {
            (true, true) => "trusted_workspaces.json + NONIUS_TRUST_PROJECT_CONFIG",
            (true, false) => "trusted_workspaces.json",
            (false, true) => "NONIUS_TRUST_PROJECT_CONFIG",
            (false, false) => unreachable!(),
        };
        format!(
            "[ok] workspace trust: trusted ({source}) — {}",
            workspace.display()
        )
    } else {
        format!(
            "[warn] workspace trust: untrusted — {} (project config/hooks stay gated)",
            workspace.display()
        )
    }
}

fn isolation_backend_line() -> String {
    #[cfg(target_os = "linux")]
    {
        match std::fs::read_to_string("/sys/kernel/security/lsm") {
            Ok(lsm) if lsm.split(',').any(|item| item.trim() == "landlock") => {
                "[ok] isolation backend: Landlock active in kernel LSM list".into()
            }
            Ok(lsm) => format!(
                "[warn] isolation backend: Landlock not listed in /sys/kernel/security/lsm ({})",
                lsm.trim()
            ),
            Err(error) => {
                format!("[warn] isolation backend: Landlock probe unavailable ({error})")
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        "[ok] isolation backend: Seatbelt (sandbox-exec, deprecated by Apple)".into()
    }
    #[cfg(windows)]
    {
        "[ok] isolation backend: Windows AppContainer".into()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        "[warn] isolation backend: unsupported platform".into()
    }
}

fn permission_lines(data_home: Option<&Path>) -> Vec<String> {
    let Some(home) = data_home else {
        return vec!["[warn] permissions: NONIUS_HOME not configured".into()];
    };
    let mut lines = Vec::new();
    lines.push(check_mode(home, 0o700, "NONIUS_HOME dir"));
    for name in SENSITIVE_FILES {
        let path = home.join(name);
        if path.exists() {
            lines.push(check_mode(&path, 0o600, name));
        } else {
            lines.push(format!("[ok] permissions {name}: not present"));
        }
    }
    lines
}

#[cfg(unix)]
fn check_mode(path: &Path, expected: u32, label: &str) -> String {
    use std::os::unix::fs::PermissionsExt;

    match std::fs::metadata(path) {
        Ok(meta) => {
            let mode = meta.permissions().mode() & 0o777;
            if mode & !expected == 0 {
                format!("[ok] permissions {label}: {mode:04o} ({})", path.display())
            } else {
                format!(
                    "[warn] permissions {label}: {mode:04o} is broader than {expected:04o} ({})",
                    path.display()
                )
            }
        }
        Err(error) => format!("[warn] permissions {label}: unavailable ({error})"),
    }
}

#[cfg(not(unix))]
fn check_mode(path: &Path, _expected: u32, label: &str) -> String {
    format!(
        "[ok] permissions {label}: Unix mode check skipped ({})",
        path.display()
    )
}

fn keyring_probe_line() -> String {
    match nonius_core::credentials::load("nonius-doctor-probe") {
        Ok(_) => "[ok] keyring: MCP OAuth keyring reachable".into(),
        Err(error) => format!("[warn] keyring: MCP OAuth keyring unavailable ({error})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-doctor-diag-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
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

    #[test]
    fn reports_trust_status_isolation_and_permissions() {
        let temp = TempDir::new();
        let home = temp.0.join("home");
        let workspace = temp.0.join("ws");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        fs::write(home.join("sessions.sqlite3"), "").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(
                home.join("sessions.sqlite3"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        }

        let lines = security_diagnostics(Some(&home), &workspace);
        let joined = lines.join("\n");
        assert!(joined.contains("workspace trust:"), "{joined}");
        assert!(joined.contains("isolation backend:"), "{joined}");
        assert!(joined.contains("permissions NONIUS_HOME dir:"), "{joined}");
        assert!(joined.contains("permissions sessions.sqlite3:"), "{joined}");
        assert!(joined.contains("keyring:"), "{joined}");

        #[cfg(unix)]
        {
            assert!(
                joined.contains("broader than 0700"),
                "expected dir perm warning: {joined}"
            );
            assert!(
                joined.contains("broader than 0600"),
                "expected file perm warning: {joined}"
            );
        }
    }
}
