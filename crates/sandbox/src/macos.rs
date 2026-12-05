//! Build Seatbelt profiles without shell interpolation.

use crate::policy::SandboxPolicy;
use loom_protocol::{LoomError, Result};
use std::{ffi::OsString, path::Path};

pub fn profile(workspace: &Path, policy: SandboxPolicy) -> Result<String> {
    let mut profile =
        String::from("(version 1)\n(deny default)\n(allow process*)\n(allow file-read*)\n");
    if policy == SandboxPolicy::WorkspaceWrite {
        let path = escape_profile_path(workspace)?;
        profile.push_str(&format!("(allow file-write* (subpath \"{path}\"))\n"));
    }
    Ok(profile)
}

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
        return Err(LoomError::Tool {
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
}
