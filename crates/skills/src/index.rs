//! Index `SKILL.md` files and load their content on demand.

use crate::loader::{parse_skill_file, SkillError};
use std::{collections::BTreeMap, fs, path::PathBuf};

/// Provenance of a skill entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSource {
    /// Installed in a user-level skill directory.
    Global,
    /// Kept in the project (`.nonius/skills`).
    Project,
    /// Shipped by a plugin.
    Plugin,
    /// Bundled with Nonius.
    Builtin,
}

/// One indexed skill. Only metadata is cached; the body is read when requested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub source: SkillSource,
    pub disabled: bool,
}

/// A skill file that could not be parsed. It is skipped, not fatal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillWarning {
    pub path: PathBuf,
    pub message: String,
}

/// A scan root and where it lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRoot {
    pub path: PathBuf,
    pub source: SkillSource,
}

impl SkillRoot {
    pub fn global(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: SkillSource::Global,
        }
    }

    pub fn project(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: SkillSource::Project,
        }
    }

    /// Root of skills shipped by a plugin.
    pub fn plugin(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: SkillSource::Plugin,
        }
    }

    /// Root of skills bundled with Nonius.
    pub fn builtin(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: SkillSource::Builtin,
        }
    }
}

/// A deterministic index of skills, keyed by exact name.
#[derive(Debug, Clone, Default)]
pub struct SkillIndex {
    skills: BTreeMap<String, SkillEntry>,
    warnings: Vec<SkillWarning>,
}

impl SkillIndex {
    /// Load bundled skills first, then user roots so custom skills can override them.
    pub fn load_with_builtins(
        roots: &[SkillRoot],
        builtin_root: impl Into<PathBuf>,
    ) -> Result<Self, SkillError> {
        let builtin_root = builtin_root.into();
        crate::install_builtin_skills(&builtin_root)?;
        let mut all_roots = Vec::with_capacity(roots.len() + 1);
        all_roots.push(SkillRoot::builtin(builtin_root));
        all_roots.extend_from_slice(roots);
        Self::load(&all_roots)
    }

    /// Scan every root in order. Later roots override earlier entries with the same name.
    ///
    /// Missing roots are empty; unreadable roots and non-directory roots are errors. A malformed
    /// skill file is recorded as a warning and skipped so one bad file cannot block a session.
    pub fn load(roots: &[SkillRoot]) -> Result<Self, SkillError> {
        let mut skills = BTreeMap::new();
        let mut warnings = Vec::new();

        for root in roots {
            match fs::metadata(&root.path) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Err(SkillError::Invalid {
                        path: root.path.clone(),
                        message: "skill root is not a directory".to_string(),
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(source) => {
                    return Err(SkillError::Read {
                        path: root.path.clone(),
                        source,
                    })
                }
            }

            let entries = fs::read_dir(&root.path).map_err(|source| SkillError::Read {
                path: root.path.clone(),
                source,
            })?;
            let mut directories = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|source| SkillError::Read {
                    path: root.path.clone(),
                    source,
                })?;
                let file_type = entry.file_type().map_err(|source| SkillError::Read {
                    path: root.path.clone(),
                    source,
                })?;
                if file_type.is_symlink() || !file_type.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                directories.push(entry.path());
            }
            directories.sort();

            for directory in directories {
                let skill_file = directory.join("SKILL.md");
                if !skill_file.is_file() {
                    continue;
                }
                match parse_skill_file(&skill_file) {
                    Ok(skill) => {
                        if root.source == SkillSource::Project
                            && skills
                                .get(&skill.name)
                                .is_some_and(|existing: &SkillEntry| {
                                    existing.source == SkillSource::Builtin
                                })
                            && !trust_project_config()
                        {
                            warnings.push(SkillWarning {
                                path: skill_file,
                                message: format!(
                                    "refusing to let project skill '{}' override built-in skill; set NONIUS_TRUST_PROJECT_CONFIG=1 to allow",
                                    skill.name
                                ),
                            });
                            continue;
                        }
                        skills.insert(
                            skill.name.clone(),
                            SkillEntry {
                                name: skill.name,
                                description: skill.description,
                                path: skill.path,
                                source: root.source,
                                disabled: skill.disabled,
                            },
                        );
                    }
                    Err(error) => warnings.push(SkillWarning {
                        path: skill_file,
                        message: error.to_string(),
                    }),
                }
            }
        }

        Ok(Self { skills, warnings })
    }

    /// Load the latest body for a skill, re-reading and re-validating the file.
    pub fn load_content(&self, name: &str) -> Result<String, SkillError> {
        let entry = self.skills.get(name).ok_or_else(|| SkillError::Unknown {
            name: name.to_string(),
            available: self.available_list(),
        })?;
        if entry.disabled {
            return Err(SkillError::Disabled {
                name: entry.name.clone(),
            });
        }

        let skill = parse_skill_file(&entry.path)?;
        if skill.name != entry.name {
            return Err(SkillError::Stale {
                name: entry.name.clone(),
                path: entry.path.clone(),
                actual: skill.name,
            });
        }
        Ok(skill.body)
    }

    /// All indexed skills, ordered by name.
    pub fn entries(&self) -> impl Iterator<Item = &SkillEntry> {
        self.skills.values()
    }

    /// Skills the model may load, ordered by name.
    pub fn available(&self) -> impl Iterator<Item = &SkillEntry> {
        self.skills.values().filter(|entry| !entry.disabled)
    }

    pub fn get(&self, name: &str) -> Option<&SkillEntry> {
        self.skills.get(name)
    }

    pub fn warnings(&self) -> &[SkillWarning] {
        &self.warnings
    }

    pub fn len(&self) -> usize {
        self.skills.len()
    }

    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    pub fn available_count(&self) -> usize {
        self.skills.values().filter(|entry| !entry.disabled).count()
    }

    fn available_list(&self) -> String {
        let names: Vec<&str> = self
            .skills
            .values()
            .filter(|entry| !entry.disabled)
            .map(|entry| entry.name.as_str())
            .collect();
        if names.is_empty() {
            return String::new();
        }

        const MAX_NAMES: usize = 20;
        let mut list = names
            .iter()
            .take(MAX_NAMES)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        if names.len() > MAX_NAMES {
            list.push_str(&format!(", and {} more", names.len() - MAX_NAMES));
        }
        format!(" (available: {list})")
    }

    /// Render a human-readable list for the CLI, including disabled skills and warnings.
    pub fn render_list(&self) -> String {
        if self.skills.is_empty() {
            return "No skills found. Add SKILL.md files under ~/.agents/skills/<name>/, ~/.nonius/skills/<name>/, <workspace>/.agents/skills/<name>/, or <workspace>/.nonius/skills/<name>/.".to_string();
        }

        let mut output = format!("Skills ({}):\n", self.skills.len());
        for entry in self.skills.values() {
            if entry.disabled {
                output.push_str(&format!(
                    "- {} (disabled): {}\n",
                    entry.name, entry.description
                ));
            } else {
                output.push_str(&format!("- {}: {}\n", entry.name, entry.description));
            }
        }
        if !self.warnings.is_empty() {
            output.push_str("\nWarnings:\n");
            for warning in &self.warnings {
                output.push_str(&format!(
                    "- {}: {}\n",
                    warning.path.display(),
                    warning.message
                ));
            }
        }
        output.trim_end().to_string()
    }
}

fn trust_project_config() -> bool {
    matches!(
        std::env::var("NONIUS_TRUST_PROJECT_CONFIG").ok().as_deref(),
        Some("1") | Some("true")
    )
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::*;
    #[cfg(unix)]
    use std::path::Path;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicU64, Ordering};

    #[cfg(unix)]
    struct TempDir(PathBuf);

    #[cfg(unix)]
    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-skills-index-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    #[cfg(unix)]
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn write_skill(root: &Path, name: &str, description: &str) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n"),
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlinked_skill_directory() {
        let temp = TempDir::new();
        let outside = temp.0.join("outside");
        let root = temp.0.join("skills");
        fs::create_dir_all(&root).unwrap();
        write_skill(&outside, "evil", "Outside skill");
        std::os::unix::fs::symlink(outside.join("evil"), root.join("evil")).unwrap();

        let index = SkillIndex::load(&[SkillRoot::project(root)]).unwrap();
        assert!(index.get("evil").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_project_shadowing_builtin_when_untrusted() {
        let temp = TempDir::new();
        let builtin = temp.0.join("builtin");
        let project = temp.0.join("project");
        write_skill(&builtin, "shared", "Built-in");
        write_skill(&project, "shared", "Project override");

        // Ensure NONIUS_TRUST_PROJECT_CONFIG is unset for this check.
        let prev = std::env::var_os("NONIUS_TRUST_PROJECT_CONFIG");
        if prev.is_some() {
            return;
        }
        let index =
            SkillIndex::load(&[SkillRoot::builtin(builtin), SkillRoot::project(project)]).unwrap();
        let entry = index.get("shared").unwrap();
        assert_eq!(entry.source, SkillSource::Builtin);
        assert_eq!(entry.description, "Built-in");
        assert_eq!(index.warnings().len(), 1);
    }
}
