//! Safe `/status` and `/diff` helpers reusing `ui::diff_view`.

#![cfg_attr(not(test), allow(dead_code))]

use crate::{
    theme::Theme,
    ui::diff_view::{render_inline_diff, InlineDiffState},
};
use ratatui::text::Line;
use std::{path::Path, process::Command};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitStatusEntry {
    pub code: String,
    pub path: String,
}

pub fn parse_status_output(output: &str) -> Vec<GitStatusEntry> {
    output
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_end();
            if trimmed.len() < 4 {
                return None;
            }
            let code = trimmed[..2].trim().to_owned();
            let path = trimmed[3..].trim().to_owned();
            if path.is_empty() {
                None
            } else {
                Some(GitStatusEntry { code, path })
            }
        })
        .collect()
}

pub fn format_status(entries: &[GitStatusEntry]) -> String {
    if entries.is_empty() {
        return "Working tree is clean.".into();
    }
    let mut lines = vec![format!("## Git Status ({} files)", entries.len())];
    for entry in entries {
        lines.push(format!("  {}  {}", entry.code, entry.path));
    }
    lines.join("\n")
}

pub fn run_git_status(workspace: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .args(["-C", &workspace.to_string_lossy(), "status", "--short"])
        .output()
        .map_err(|err| format!("failed to run git status: {err}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(format_status(&parse_status_output(&text)))
}

pub fn run_git_diff(workspace: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .args(["-C", &workspace.to_string_lossy(), "diff"])
        .output()
        .map_err(|err| format!("failed to run git diff: {err}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if text.trim().is_empty() {
        Ok("No unstaged diff.".into())
    } else {
        Ok(text)
    }
}

pub fn render_diff_output(diff: &str, theme: &Theme) -> Vec<Line<'static>> {
    let state = InlineDiffState::parse(diff);
    render_inline_diff(&state, theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_git_status_output() {
        let raw = " M Cargo.toml\n?? frontends/tui/src/ui/git_view.rs\n";
        let entries = parse_status_output(raw);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].code, "M");
        assert_eq!(entries[0].path, "Cargo.toml");
        assert_eq!(entries[1].code, "??");
        let formatted = format_status(&entries);
        assert!(formatted.contains("Git Status (2 files)"));
        assert!(formatted.contains("Cargo.toml"));
    }

    #[test]
    fn empty_status_reports_clean_tree() {
        assert_eq!(format_status(&[]), "Working tree is clean.");
    }

    #[test]
    fn git_status_and_diff_outside_repo_return_clean_error() {
        let dir = std::env::temp_dir().join(format!("nonius-nogit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let status_err = run_git_status(&dir).unwrap_err();
        let diff_err = run_git_diff(&dir).unwrap_err();
        assert!(!status_err.is_empty());
        assert!(!diff_err.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_diff_via_inline_diff_view() {
        let diff = "--- a/foo.rs\n+++ b/foo.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n";
        let lines = render_diff_output(diff, &Theme::default());
        assert!(!lines.is_empty());
        let joined: String = lines
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("old"));
        assert!(joined.contains("new"));
    }
}
