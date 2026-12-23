//! AppContainer process isolation and Windows path checks.
//!
//! Staging semantics (P-05): the Windows AppContainer worker copies the workspace
//! into a private staging directory, executes the child there, and applies changes
//! back on exit when `WorkspaceWrite` is active. Absolute paths embedded inside
//! command arguments are NOT rewritten to the staging directory. Full runtime
//! parity requires native Windows validation.
use std::path::Path;

#[cfg(windows)]
use crate::SandboxPolicy;
#[cfg(windows)]
use sandboxrs_windows::{BackendKind, BackendPreference, Sandbox};
use std::ffi::OsString;

const WORKER: &str = "--nonius-windows-sandbox-worker";
const ALLOW_ENV_PREFIX: &str = "--nonius-allow-env=";

pub(crate) fn sandbox_command_with_env(
    workspace: &Path,
    policy: crate::SandboxPolicy,
    program: &Path,
    args: &[String],
    allowed_env: &[String],
) -> nonius_protocol::Result<(OsString, Vec<OsString>)> {
    let worker = std::env::current_exe().map_err(|error| {
        nonius_protocol::NoniusError::Internal(format!(
            "cannot locate Windows sandbox launcher: {error}"
        ))
    })?;
    let mode = match policy {
        crate::SandboxPolicy::ReadOnly => "ro",
        crate::SandboxPolicy::WorkspaceWrite => "rw",
        crate::SandboxPolicy::Full => {
            return Err(nonius_protocol::NoniusError::Internal(
                "unrestricted mode must not use the Windows sandbox launcher".into(),
            ))
        }
    };
    let mut wrapped = vec![WORKER.into(), mode.into(), workspace.as_os_str().into()];
    let clean_keys: Vec<&str> = allowed_env
        .iter()
        .map(String::as_str)
        .filter(|key| !key.is_empty() && !key.contains(',') && !key.contains('='))
        .collect();
    if !clean_keys.is_empty() {
        wrapped.push(format!("{ALLOW_ENV_PREFIX}{}", clean_keys.join(",")).into());
    }
    wrapped.push(program.as_os_str().into());
    wrapped.extend(args.iter().map(OsString::from));
    Ok((worker.into_os_string(), wrapped))
}

#[cfg(any(windows, test))]
fn parse_worker_allow_env(next: Option<OsString>) -> (Vec<String>, Option<OsString>) {
    match next {
        Some(value) => {
            if let Some(raw) = value
                .to_str()
                .and_then(|s| s.strip_prefix(ALLOW_ENV_PREFIX))
            {
                let keys = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|key| !key.is_empty())
                    .map(str::to_owned)
                    .collect();
                (keys, None)
            } else {
                (Vec::new(), Some(value))
            }
        }
        None => (Vec::new(), None),
    }
}

pub fn run_worker() -> Option<i32> {
    #[cfg(windows)]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some(std::ffi::OsStr::new(WORKER)) {
            return Some(launch_worker(args).unwrap_or_else(|error| {
                eprintln!("nonius: Windows AppContainer launch failed: {error}");
                125
            }));
        }
    }
    None
}

pub fn app_container_status() -> (bool, String) {
    #[cfg(windows)]
    {
        let probe = Sandbox::probe();
        if let Some(entry) = probe.entries.iter().find(|entry| entry.usable) {
            if entry.backend == BackendKind::AppContainer {
                return (true, entry.detail.clone());
            }
        }
        if let Some(entry) = probe
            .entries
            .into_iter()
            .find(|entry| entry.backend == BackendKind::AppContainer && !entry.usable)
        {
            return (false, entry.detail);
        }
        (
            false,
            "required AppContainer backend was not selected".into(),
        )
    }
    #[cfg(not(windows))]
    (false, "Windows AppContainer is unavailable".into())
}

#[cfg(windows)]
fn launch_worker(
    mut args: impl Iterator<Item = OsString>,
) -> Result<i32, Box<dyn std::error::Error>> {
    use nonius_platform::{exec::resolve_executable, os::Os};
    use std::path::PathBuf;

    let mode = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("ro") => SandboxPolicy::ReadOnly,
        Some("rw") => SandboxPolicy::WorkspaceWrite,
        _ => return Err("missing or invalid AppContainer policy".into()),
    };
    let workspace = PathBuf::from(args.next().ok_or("missing workspace path")?).canonicalize()?;
    let cwd = std::env::current_dir()?.canonicalize()?;
    if !workspace.is_dir() || !cwd.starts_with(&workspace) {
        return Err("AppContainer working directory is outside its workspace".into());
    }
    let (extra_allowed, maybe_program) = parse_worker_allow_env(args.next());
    let program = PathBuf::from(
        maybe_program
            .or_else(|| args.next())
            .ok_or("missing command program")?,
    );
    let executable = if program.is_absolute() {
        program
    } else {
        resolve_executable(
            Os::Windows,
            std::env::var("PATH").ok().as_deref(),
            std::env::var("PATHEXT").ok().as_deref(),
            program.to_str().ok_or("invalid command path")?,
            &workspace,
        )
        .ok_or("could not resolve AppContainer command")?
    }
    .canonicalize()?;
    if !executable.is_file() {
        return Err("AppContainer command must be a regular executable".into());
    }
    if executable
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return Err(
            "AppContainer needs a native executable (switch from .cmd/.bat wrappers like npx.cmd to node.exe <script.js>)"
                .into(),
        );
    }

    let scratch = tempfile::tempdir()?;
    let private = scratch.path().canonicalize()?;
    if private.starts_with(&workspace) {
        return Err("AppContainer staging directory must be outside the workspace".into());
    }
    let stage = private.join("workspace");
    let temp = private.join("temp");
    std::fs::create_dir(&temp)?;
    let snapshot = crate::windows_stage::StagedWorkspace::copy(&workspace, &stage)?;
    let staged_cwd = stage.join(cwd.strip_prefix(&workspace)?);
    let executable = match executable.strip_prefix(&workspace) {
        Ok(relative) => stage.join(relative),
        Err(_) => executable,
    };
    let builder = if mode == SandboxPolicy::ReadOnly {
        Sandbox::builder(&temp).read_only(&stage)
    } else {
        Sandbox::builder(&stage).read_write(&temp)
    };
    let sandbox = builder
        .preferred_backend(BackendPreference::AppContainer)
        .identity("nonius")
        .build()?;
    // sandboxrs 0.1.1 may return the experimental backend even when AppContainer is requested.
    if sandbox.backend() != BackendKind::AppContainer {
        return Err("Windows launcher could not select the required AppContainer backend".into());
    }

    let mut command = sandbox.command(&executable);
    command.env_clear();
    // Use ONLY internal launch metadata keys (never user-mutable env vars, R4-01).
    for (key, value) in nonius_platform::process::safe_child_environment_with_extra(
        Os::Windows,
        std::env::vars_os(),
        &extra_allowed,
    ) {
        command.env(key, value);
    }
    // shortcut: sandboxrs-windows 0.1.1 returns SandboxCommand (not std::process::Command),
    // so command-group cannot wrap it directly.
    let mut child = command
        .current_dir(staged_cwd)
        .env("NONIUS_WORKSPACE", &stage)
        .env("TEMP", &temp)
        .env("TMP", &temp)
        .args(args)
        .spawn()?;
    let status = child.wait()?;
    drop(child);
    drop(sandbox);
    if mode == SandboxPolicy::WorkspaceWrite {
        snapshot.apply(&stage, &workspace)?;
    }
    Ok(status.code().unwrap_or(125))
}

fn normalized_components(path: &Path) -> Option<Vec<String>> {
    let text = path.to_string_lossy();
    let mut out = Vec::new();
    for component in text.split(['/', '\\']) {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return None;
        }
        out.push(component.to_owned());
    }
    Some(out)
}

pub fn path_is_within(root: &Path, candidate: &Path) -> bool {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let candidate = std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    let (Some(root_components), Some(candidate_components)) = (
        normalized_components(&root),
        normalized_components(&candidate),
    ) else {
        return false;
    };
    if candidate_components.len() < root_components.len() {
        return false;
    }
    root_components
        .iter()
        .zip(candidate_components.iter())
        .all(|(r, c)| r.eq_ignore_ascii_case(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_comparison_is_component_based_and_case_insensitive() {
        assert!(path_is_within(
            Path::new(r"C:\Work\Project"),
            Path::new(r"c:\work\project\src\main.rs")
        ));
        assert!(!path_is_within(
            Path::new(r"C:\Work\Project"),
            Path::new(r"C:\Work\Project-old\main.rs")
        ));
    }

    #[test]
    fn path_is_within_rejects_parent_traversal() {
        assert!(!path_is_within(
            Path::new(r"C:\Work\Project"),
            Path::new(r"C:\Work\Project\..\Other\secret.txt")
        ));
        assert!(!path_is_within(
            Path::new("/work/project"),
            Path::new("/work/project/src/../../etc/passwd")
        ));
        assert!(path_is_within(
            Path::new(r"C:\Work\Project"),
            Path::new(r"C:\Work\Project\.\src\main.rs")
        ));
    }

    #[test]
    fn worker_allow_env_comes_from_launch_metadata_only() {
        let (_exe, args) = sandbox_command_with_env(
            Path::new(r"C:\Work"),
            crate::SandboxPolicy::ReadOnly,
            Path::new(r"C:\node.exe"),
            &["server.js".into()],
            &["MCP_TEST_MARKER".into()],
        )
        .unwrap();
        assert_eq!(args[3], "--nonius-allow-env=MCP_TEST_MARKER");
        let (parsed, leftover) = parse_worker_allow_env(Some(args[3].clone()));
        assert_eq!(parsed, vec!["MCP_TEST_MARKER"]);
        assert!(leftover.is_none());

        let (empty, prog) = parse_worker_allow_env(Some(OsString::from("node.exe")));
        assert!(empty.is_empty());
        assert_eq!(prog.as_deref(), Some(std::ffi::OsStr::new("node.exe")));
    }
}
