#![allow(dead_code)]

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillScope {
    Project,
    Global,
}

impl SkillScope {
    fn label(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Global => "global",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub scope: SkillScope,
    pub enabled: bool,
    pub description: String,
}

/// Toggles `enabled` for the entry matching both `name` and `scope`.
/// Returns `true` if a matching entry was found and toggled.
pub fn toggle_skill(entries: &mut [SkillEntry], name: &str, scope: SkillScope) -> bool {
    for entry in entries {
        if entry.name == name && entry.scope == scope {
            entry.enabled = !entry.enabled;
            return true;
        }
    }
    false
}

/// Detects enabled skill names present in more than one scope and returns warning strings.
pub fn detect_skill_conflicts(entries: &[SkillEntry]) -> Vec<String> {
    let mut by_name: BTreeMap<&str, (bool, bool)> = BTreeMap::new();

    for entry in entries.iter().filter(|e| e.enabled) {
        let scopes = by_name.entry(entry.name.as_str()).or_insert((false, false));
        match entry.scope {
            SkillScope::Project => scopes.0 = true,
            SkillScope::Global => scopes.1 = true,
        }
    }

    by_name
        .into_iter()
        .filter(|(_, (in_project, in_global))| *in_project && *in_global)
        .map(|(name, _)| format!("Skill conflict: '{name}' enabled in both Project and Global"))
        .collect()
}

/// Formats a human-readable report of skills, their state, scope, description, and conflicts.
pub fn format_skills_report(entries: &[SkillEntry]) -> String {
    let mut lines = Vec::with_capacity(entries.len() + 2);

    if entries.is_empty() {
        lines.push("No skills configured.".to_string());
        return lines.join("\n");
    }

    for entry in entries {
        let state = if entry.enabled { "[on]" } else { "[off]" };
        let scope = entry.scope.label();
        if entry.description.is_empty() {
            lines.push(format!("{state} ({scope}) {}", entry.name));
        } else {
            lines.push(format!(
                "{state} ({scope}) {} - {}",
                entry.name, entry.description
            ));
        }
    }

    let conflicts = detect_skill_conflicts(entries);
    if !conflicts.is_empty() {
        lines.push(String::new());
        lines.push("Conflicts:".to_string());
        for warning in conflicts {
            lines.push(format!("- {warning}"));
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, scope: SkillScope, enabled: bool, description: &str) -> SkillEntry {
        SkillEntry {
            name: name.to_string(),
            scope,
            enabled,
            description: description.to_string(),
        }
    }

    #[test]
    fn toggles_skill_enabled_state() {
        let mut entries = vec![
            skill("/deploy", SkillScope::Project, true, "Deploy project"),
            skill("/deploy", SkillScope::Global, false, "Deploy global"),
        ];

        assert!(toggle_skill(&mut entries, "/deploy", SkillScope::Project));
        assert!(!entries[0].enabled);
        assert!(!entries[1].enabled);

        assert!(toggle_skill(&mut entries, "/deploy", SkillScope::Global));
        assert!(entries[1].enabled);

        assert!(!toggle_skill(&mut entries, "/missing", SkillScope::Project));
    }

    #[test]
    fn detects_duplicate_skill_name_conflicts() {
        let entries = vec![
            skill("/deploy", SkillScope::Project, true, "Project deploy"),
            skill("/deploy", SkillScope::Global, true, "Global deploy"),
            skill("/lint", SkillScope::Project, true, "Project lint"),
            skill("/lint", SkillScope::Global, false, "Disabled global lint"),
            skill("/test", SkillScope::Global, true, "Global test"),
        ];

        let conflicts = detect_skill_conflicts(&entries);
        assert_eq!(
            conflicts,
            vec!["Skill conflict: '/deploy' enabled in both Project and Global"]
        );
    }

    #[test]
    fn formats_skills_report_with_scope_and_warnings() {
        let entries = vec![
            skill("/deploy", SkillScope::Project, true, "Project deploy"),
            skill("/deploy", SkillScope::Global, true, "Global deploy"),
            skill("/fmt", SkillScope::Global, false, "Format code"),
        ];

        let report = format_skills_report(&entries);
        assert!(report.contains("[on] (project) /deploy - Project deploy"));
        assert!(report.contains("[on] (global) /deploy - Global deploy"));
        assert!(report.contains("[off] (global) /fmt - Format code"));
        assert!(report.contains("Conflicts:"));
        assert!(report.contains("Skill conflict: '/deploy' enabled in both Project and Global"));
    }
}
