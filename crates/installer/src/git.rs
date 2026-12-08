//! Git-backed plugin installation.

use std::path::Path;
use std::process::Command;

use loom_marketplace::{Source, SourceKind};
use loom_protocol::{LoomError, Result};

/// Clone a git source into `dest` and return the checked-out commit.
pub fn install(source: &Source, dest: &Path) -> Result<String> {
    if source.kind != SourceKind::Git {
        return Err(LoomError::Config(
            "git::install requires a git source".into(),
        ));
    }
    if dest.exists() {
        return Err(LoomError::Config(format!(
            "destination already exists: {}",
            dest.display()
        )));
    }
    ensure_git()?;
    let destination = dest.to_string_lossy().to_string();
    run(
        "git",
        &[
            "clone",
            "--quiet",
            "--",
            source.value.as_str(),
            destination.as_str(),
        ],
        "clone",
    )?;
    if let Some(rev) = &source.rev {
        let commit = resolve_commit(dest, rev)?;
        run(
            "git",
            &[
                "-C",
                &destination,
                "checkout",
                "--quiet",
                "--detach",
                &commit,
                "--",
            ],
            "checkout",
        )?;
    }
    revision(dest)
}

/// Return the current commit hash, if the directory is a git work tree.
pub fn revision(dest: &Path) -> Result<String> {
    let output = Command::new("git")
        .args(["-C"])
        .arg(dest)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|source| LoomError::Config(format!("could not run git: {source}")))?;
    if !output.status.success() {
        return Err(LoomError::Config(format!(
            "could not resolve git revision in {}: {}",
            dest.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn resolve_commit(dest: &Path, rev: &str) -> Result<String> {
    let branch = rev.strip_prefix("refs/heads/").unwrap_or(rev);
    let remote_branch = format!("refs/remotes/origin/{branch}");
    for reference in [rev, remote_branch.as_str()] {
        let output = Command::new("git")
            .arg("-C")
            .arg(dest)
            .args(["rev-parse", "--verify", "--end-of-options"])
            .arg(format!("{reference}^{{commit}}"))
            .output()
            .map_err(|error| LoomError::Config(format!("could not run git: {error}")))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
    }
    Err(LoomError::Config(format!(
        "could not resolve git revision '{rev}'"
    )))
}

fn ensure_git() -> Result<()> {
    let output = Command::new("git")
        .arg("--version")
        .output()
        .map_err(|source| {
            LoomError::Config(format!("git is not available; install Git first: {source}"))
        })?;
    if !output.status.success() {
        return Err(LoomError::Config("git is not available".into()));
    }
    Ok(())
}

fn run(program: &str, args: &[&str], what: &str) -> Result<()> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|source| LoomError::Config(format!("could not run {program}: {source}")))?;
    if !output.status.success() {
        return Err(LoomError::Config(format!(
            "git {what} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}
