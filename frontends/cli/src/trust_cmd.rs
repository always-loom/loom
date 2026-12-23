//! Manage trusted workspaces for project configuration.

use nonius_core::{is_workspace_trusted, trust_workspace, untrust_workspace, CoreBuilder};
use nonius_protocol::{NoniusError, Result};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const TRUSTED_WORKSPACES_FILE: &str = "trusted_workspaces.json";

pub fn run_trust(status: bool) -> Result<()> {
    let (data_home, workspace) = context()?;
    if status {
        let trusted = is_workspace_trusted(&data_home, &workspace);
        let entries = list_trusted_workspaces(&data_home);
        print!("{}", format_status(&workspace, trusted, &entries));
        return Ok(());
    }
    trust_workspace(&data_home, &workspace)?;
    println!("Trusted workspace: {}", workspace.display());
    Ok(())
}

pub fn run_untrust() -> Result<()> {
    let (data_home, workspace) = context()?;
    if untrust_workspace(&data_home, &workspace)? {
        println!("Removed trust for workspace: {}", workspace.display());
    } else {
        println!("Workspace was not trusted: {}", workspace.display());
    }
    Ok(())
}

fn context() -> Result<(PathBuf, PathBuf)> {
    let builder = CoreBuilder::discover()?;
    let data_home = builder
        .data_home()
        .ok_or_else(|| {
            NoniusError::Config("data directory not found; set NONIUS_HOME or HOME".into())
        })?
        .to_path_buf();
    let workspace = std::env::current_dir().map_err(|error| {
        NoniusError::Config(format!("working directory is unavailable: {error}"))
    })?;
    Ok((data_home, workspace))
}

fn list_trusted_workspaces(data_home: &Path) -> Vec<String> {
    let path = data_home.join(TRUSTED_WORKSPACES_FILE);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Vec<String>>(&bytes).unwrap_or_default(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => Vec::new(),
    }
}

fn format_status(workspace: &Path, trusted: bool, entries: &[String]) -> String {
    let mut out = format!(
        "Current workspace ({}): {}\n",
        workspace.display(),
        if trusted { "trusted" } else { "untrusted" }
    );
    if entries.is_empty() {
        out.push_str("Trusted workspaces: none\n");
    } else {
        out.push_str("Trusted workspaces:\n");
        for entry in entries {
            out.push_str(&format!("  {entry}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_status_lists_and_untrusts_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let data_home = dir.path().join("nonius-home");
        let workspace = dir.path().join("repo");
        fs::create_dir_all(&workspace).unwrap();

        assert!(!is_workspace_trusted(&data_home, &workspace));
        assert!(list_trusted_workspaces(&data_home).is_empty());

        trust_workspace(&data_home, &workspace).unwrap();
        assert!(is_workspace_trusted(&data_home, &workspace));

        let entries = list_trusted_workspaces(&data_home);
        assert_eq!(entries.len(), 1);
        let status = format_status(&workspace, true, &entries);
        assert!(status.contains("trusted"));
        assert!(status.contains(&entries[0]));

        assert!(untrust_workspace(&data_home, &workspace).unwrap());
        assert!(!is_workspace_trusted(&data_home, &workspace));
        assert!(list_trusted_workspaces(&data_home).is_empty());
    }
}
