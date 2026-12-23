#![cfg_attr(not(test), allow(dead_code))]

use std::collections::HashSet;
use std::fs;
use std::path::Path;

const SUPPORTED_EXTENSIONS: [&str; 3] = ["md", "txt", "toml"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomCommand {
    pub name: String,
    pub description: String,
    pub source: String,
}

/// Scans `dir` for `.md`, `.txt`, and `.toml` command files and returns them sorted by name.
///
/// Returns an empty list if `dir` does not exist or cannot be read.
pub fn scan_commands_dir(dir: &Path, source: &str) -> Vec<CustomCommand> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut commands = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !SUPPORTED_EXTENSIONS
            .iter()
            .any(|supported| ext.eq_ignore_ascii_case(supported))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let name = stem.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let description = fs::read_to_string(&path)
            .ok()
            .map(|content| extract_description(&content))
            .unwrap_or_default();

        commands.push(CustomCommand {
            name,
            description,
            source: source.to_string(),
        });
    }

    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
}

/// Loads custom commands from `<workspace>/.nonius/commands` (higher priority)
/// and `<home>/.nonius/commands`, deduplicating by command name.
pub fn load_custom_commands(workspace: Option<&Path>, home: Option<&Path>) -> Vec<CustomCommand> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();

    if let Some(ws) = workspace {
        let dir = ws.join(".nonius").join("commands");
        for cmd in scan_commands_dir(&dir, "project") {
            if seen.insert(cmd.name.clone()) {
                result.push(cmd);
            }
        }
    }

    if let Some(h) = home {
        let dir = h.join(".nonius").join("commands");
        for cmd in scan_commands_dir(&dir, "home") {
            if seen.insert(cmd.name.clone()) {
                result.push(cmd);
            }
        }
    }

    result.sort_by(|a, b| a.name.cmp(&b.name));
    result
}

/// Filters commands by a slash prefix using case-insensitive prefix or substring matching.
pub fn filter_slash_commands<'a>(
    commands: &'a [CustomCommand],
    prefix: &str,
) -> Vec<&'a CustomCommand> {
    let needle = prefix.trim().strip_prefix('/').unwrap_or(prefix.trim());
    let needle = needle.to_ascii_lowercase();
    if needle.is_empty() {
        return commands.iter().collect();
    }

    let mut prefix_matches = Vec::new();
    let mut substring_matches = Vec::new();
    for cmd in commands {
        let name_lower = cmd.name.to_ascii_lowercase();
        if name_lower.starts_with(&needle) {
            prefix_matches.push(cmd);
        } else if name_lower.contains(&needle) {
            substring_matches.push(cmd);
        }
    }

    prefix_matches.extend(substring_matches);
    prefix_matches
}

fn extract_description(content: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches("//")
            .trim();
        if !cleaned.is_empty() {
            return cleaned.to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nonius_custom_commands_{}_{}_{}",
            label,
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn discovers_commands_from_project_and_home_dirs() {
        let ws = make_temp_dir("ws");
        let home = make_temp_dir("home");
        let ws_cmds = ws.join(".nonius").join("commands");
        let home_cmds = home.join(".nonius").join("commands");
        fs::create_dir_all(&ws_cmds).expect("create ws commands dir");
        fs::create_dir_all(&home_cmds).expect("create home commands dir");

        fs::write(ws_cmds.join("review.md"), "# Project review\nDetails").expect("write review");
        fs::write(ws_cmds.join("deploy.toml"), "# Deploy app\n").expect("write deploy");
        fs::write(ws_cmds.join("ignored.json"), "{}").expect("write ignored");
        fs::write(home_cmds.join("review.txt"), "Home review").expect("write home review");
        fs::write(home_cmds.join("notes.txt"), "// Quick notes").expect("write notes");

        let commands = load_custom_commands(Some(&ws), Some(&home));
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].name, "deploy");
        assert_eq!(commands[0].description, "Deploy app");
        assert_eq!(commands[0].source, "project");
        assert_eq!(commands[1].name, "notes");
        assert_eq!(commands[1].description, "Quick notes");
        assert_eq!(commands[1].source, "home");
        assert_eq!(commands[2].name, "review");
        assert_eq!(commands[2].description, "Project review");
        assert_eq!(commands[2].source, "project");

        let _ = fs::remove_dir_all(&ws);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn filters_by_slash_prefix() {
        let commands = vec![
            CustomCommand {
                name: "review".to_string(),
                description: "Review diff".to_string(),
                source: "project".to_string(),
            },
            CustomCommand {
                name: "code-review".to_string(),
                description: "Deep review".to_string(),
                source: "home".to_string(),
            },
            CustomCommand {
                name: "deploy".to_string(),
                description: "Deploy".to_string(),
                source: "project".to_string(),
            },
        ];

        let all = filter_slash_commands(&commands, "/");
        assert_eq!(all.len(), 3);

        let rev = filter_slash_commands(&commands, "/REV");
        assert_eq!(rev.len(), 2);
        assert_eq!(rev[0].name, "review");
        assert_eq!(rev[1].name, "code-review");

        let none = filter_slash_commands(&commands, "/missing");
        assert!(none.is_empty());
    }
}
