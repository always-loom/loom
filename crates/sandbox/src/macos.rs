//! Build Seatbelt profiles without shell interpolation.

use crate::policy::SandboxPolicy;
use nonius_protocol::{NoniusError, Result};
use std::{ffi::OsString, path::Path};

const MINIMAL_READ_DIRS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library",
    "/private/etc/ssl",
];

const TOOLCHAIN_READ_DIRS: &[&str] = &["/opt/homebrew", "/usr/local"];

const HOME_TOOLCHAIN_DIRS: &[&str] = &[
    ".cargo/bin",
    ".cargo/registry",
    ".cargo/git",
    ".rustup",
    ".nvm",
    ".fnm",
    ".volta",
    ".asdf",
];

const MINIMAL_READ_FILES: &[&str] = &["/dev/null", "/dev/urandom", "/dev/zero"];

const SENSITIVE_HOME_DIRS: &[&str] = &[".ssh", ".aws", ".nonius", ".gnupg", ".config/gcloud"];

const SENSITIVE_HOME_FILES: &[&str] = &[".cargo/credentials", ".cargo/credentials.toml"];

pub fn profile(workspace: &Path, policy: SandboxPolicy) -> Result<String> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    profile_with_home(workspace, policy, home.as_deref())
}

fn profile_with_home(
    workspace: &Path,
    policy: SandboxPolicy,
    home: Option<&Path>,
) -> Result<String> {
    let mut profile = String::from("(version 1)\n(deny default)\n(allow process*)\n");
    for dir in MINIMAL_READ_DIRS {
        profile.push_str(&format!("(allow file-read* (subpath \"{dir}\"))\n"));
    }
    for dir in TOOLCHAIN_READ_DIRS {
        let candidate = Path::new(dir);
        if candidate.is_dir() {
            let resolved =
                std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
            let escaped = escape_profile_path(&resolved)?;
            profile.push_str(&format!("(allow file-read* (subpath \"{escaped}\"))\n"));
        }
    }
    for file in MINIMAL_READ_FILES {
        profile.push_str(&format!("(allow file-read* (literal \"{file}\"))\n"));
    }
    let resolved_workspace =
        std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let path = escape_profile_path(&resolved_workspace)?;
    profile.push_str(&format!("(allow file-read* (subpath \"{path}\"))\n"));
    if let Some(home) = home {
        let canonical_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        for dir in HOME_TOOLCHAIN_DIRS {
            let candidate = home.join(dir);
            if candidate.is_dir() {
                let resolved = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                // Validate canonicalized path remains inside home (no symlink escape).
                if !resolved.starts_with(&canonical_home) {
                    continue;
                }
                let escaped = escape_profile_path(&resolved)?;
                profile.push_str(&format!("(allow file-read* (subpath \"{escaped}\"))\n"));
            }
        }
        for dir in SENSITIVE_HOME_DIRS {
            let denied = escape_profile_path(&home.join(dir))?;
            profile.push_str(&format!("(deny file-read* (subpath \"{denied}\"))\n"));
        }
        for file in SENSITIVE_HOME_FILES {
            let denied = escape_profile_path(&home.join(file))?;
            profile.push_str(&format!("(deny file-read* (literal \"{denied}\"))\n"));
        }
    }
    if policy == SandboxPolicy::WorkspaceWrite {
        profile.push_str(&format!("(allow file-write* (subpath \"{path}\"))\n"));
    }
    Ok(profile)
}

/// Wrap a command in `sandbox-exec` with a Seatbelt profile.
///
/// Note: `sandbox-exec` is deprecated on macOS; callers should fail closed or fall back to
/// explicit approval/unsandboxed warning if Apple removes it in a future OS release.
pub fn sandbox_exec_command(
    workspace: &Path,
    policy: SandboxPolicy,
    program: &Path,
    args: &[String],
) -> Result<(OsString, Vec<OsString>)> {
    let profile = profile(workspace, policy)?;
    let mut wrapped = vec![
        OsString::from("-p"),
        OsString::from(profile),
        program.as_os_str().to_owned(),
    ];
    wrapped.extend(args.iter().map(OsString::from));
    Ok((OsString::from("sandbox-exec"), wrapped))
}

fn escape_profile_path(path: &Path) -> Result<String> {
    let path = path.to_string_lossy();
    if path.chars().any(char::is_control) {
        return Err(NoniusError::Tool {
            name: "sandbox".into(),
            message:
                "workspace path contains control characters that cannot be used in a Seatbelt profile"
                    .into(),
        });
    }
    Ok(path.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_scopes_writes_to_workspace_and_denies_network_by_default() {
        let profile = profile(Path::new("/tmp/Workspace"), SandboxPolicy::WorkspaceWrite).unwrap();
        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(allow file-write* (subpath \"/tmp/Workspace\"))"));
        assert!(!profile.contains("network"));
    }

    #[test]
    fn profile_escapes_quotes_and_backslashes() {
        let profile = profile(
            Path::new(r#"C:\work\"project"#),
            SandboxPolicy::WorkspaceWrite,
        )
        .unwrap();
        assert!(profile.contains(r#"C:\\work\\\"project"#));
    }

    #[test]
    fn profile_uses_allowlist_and_denies_sensitive_dot_dirs() {
        let home = Path::new("/Users/alice");
        let profile = profile_with_home(
            Path::new("/tmp/Workspace"),
            SandboxPolicy::ReadOnly,
            Some(home),
        )
        .unwrap();
        assert!(!profile.contains("(allow file-read*)\n"));
        assert!(profile.contains("(allow file-read* (subpath \"/usr\"))"));
        assert!(profile.contains("(allow file-read* (literal \"/dev/null\"))"));
        assert!(profile.contains("(allow file-read* (subpath \"/tmp/Workspace\"))"));
        for dir in SENSITIVE_HOME_DIRS {
            assert!(profile.contains(&format!(
                "(deny file-read* (subpath \"/Users/alice/{dir}\"))"
            )));
        }
    }

    #[test]
    fn profile_allows_existing_toolchain_roots_and_keeps_home_secrets_denied() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let cargo_bin = home.join(".cargo").join("bin");
        std::fs::create_dir_all(&cargo_bin).unwrap();
        let creds = home.join(".cargo").join("credentials.toml");
        std::fs::write(&creds, "token = \"secret\"").unwrap();
        let ws = home.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let profile = profile_with_home(&ws, SandboxPolicy::ReadOnly, Some(home)).unwrap();
        let resolved_cargo_bin = std::fs::canonicalize(&cargo_bin).unwrap();
        assert!(profile.contains(&format!(
            "(allow file-read* (subpath \"{}\"))",
            resolved_cargo_bin.display()
        )));
        assert!(!profile.contains(&format!(
            "(allow file-read* (subpath \"{}/.cargo\"))",
            home.display()
        )));
        assert!(profile.contains(&format!(
            "(deny file-read* (literal \"{}/.cargo/credentials.toml\"))",
            home.display()
        )));
        assert!(profile.contains(&format!(
            "(deny file-read* (subpath \"{}/.ssh\"))",
            home.display()
        )));
        assert!(!profile.contains(&format!(
            "(allow file-read* (subpath \"{}\"))",
            home.display()
        )));
    }

    #[cfg(unix)]
    #[test]
    fn profile_canonicalizes_symlinked_workspace() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_workspace = dir.path().join("real");
        std::fs::create_dir(&real_workspace).unwrap();
        let link_workspace = dir.path().join("link");
        symlink(&real_workspace, &link_workspace).unwrap();

        let expected = std::fs::canonicalize(&real_workspace).unwrap();
        let profile =
            profile_with_home(&link_workspace, SandboxPolicy::WorkspaceWrite, None).unwrap();
        let expected_str = expected.to_string_lossy();
        assert!(profile.contains(&format!("(allow file-read* (subpath \"{expected_str}\"))")));
        assert!(profile.contains(&format!("(allow file-write* (subpath \"{expected_str}\"))")));
    }
}
