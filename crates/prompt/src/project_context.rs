//! Load project instructions from `AGENTS.md` at the workspace root.

use nonius_protocol::{NoniusError, Result};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

const MAX_INSTRUCTIONS_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectContext {
    root: PathBuf,
    instructions: Option<String>,
}

impl ProjectContext {
    pub fn load(root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root.as_ref()).map_err(|error| {
            NoniusError::Config(format!(
                "could not access project root {}: {error}",
                root.as_ref().display()
            ))
        })?;
        if !root.is_dir() {
            return Err(NoniusError::Config(format!(
                "project root is not a directory: {}",
                root.display()
            )));
        }

        let agents_file = root.join("AGENTS.md");
        let canonical_agents_file = match fs::canonicalize(&agents_file) {
            Ok(path) => path,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Self {
                    root,
                    instructions: None,
                });
            }
            Err(error) => {
                return Err(NoniusError::Config(format!(
                    "could not access {}: {error}",
                    agents_file.display()
                )));
            }
        };
        if !canonical_agents_file.starts_with(&root) {
            return Err(NoniusError::Config(
                "the project AGENTS.md resolves outside the project root".into(),
            ));
        }
        if !canonical_agents_file.is_file() {
            return Err(NoniusError::Config(
                "project AGENTS.md must be a regular file".into(),
            ));
        }

        let mut bytes = Vec::new();
        File::open(&canonical_agents_file)
            .and_then(|file| {
                file.take(MAX_INSTRUCTIONS_BYTES + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|error| {
                NoniusError::Config(format!("could not read {}: {error}", agents_file.display()))
            })?;
        if bytes.len() as u64 > MAX_INSTRUCTIONS_BYTES {
            return Err(NoniusError::Config(format!(
                "{} exceeds the {}-byte limit",
                agents_file.display(),
                MAX_INSTRUCTIONS_BYTES
            )));
        }
        let instructions = String::from_utf8(bytes).map_err(|error| {
            NoniusError::Config(format!(
                "{} is not valid UTF-8 text: {error}",
                agents_file.display()
            ))
        })?;
        let instructions = (!instructions.trim().is_empty()).then_some(instructions);

        Ok(Self { root, instructions })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "nonius-project-context-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn loads_project_instructions_and_allows_missing_file() {
        let temp = TestDir::new();
        let empty = ProjectContext::load(&temp.0).unwrap();
        assert_eq!(empty.root(), fs::canonicalize(&temp.0).unwrap());
        assert_eq!(empty.instructions(), None);

        fs::write(temp.0.join("AGENTS.md"), "  Use stable Rust.\n").unwrap();
        let context = ProjectContext::load(&temp.0).unwrap();
        assert_eq!(context.instructions(), Some("  Use stable Rust.\n"));
    }

    #[test]
    fn rejects_oversized_and_non_utf8_instruction_files() {
        let temp = TestDir::new();
        fs::write(
            temp.0.join("AGENTS.md"),
            vec![b'a'; (MAX_INSTRUCTIONS_BYTES + 1) as usize],
        )
        .unwrap();
        assert!(ProjectContext::load(&temp.0)
            .unwrap_err()
            .to_string()
            .contains("exceeds the"));

        fs::write(temp.0.join("AGENTS.md"), [0xff]).unwrap();
        assert!(ProjectContext::load(&temp.0)
            .unwrap_err()
            .to_string()
            .contains("UTF-8"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_agents_file_symlinks_that_escape_the_project() {
        use std::os::unix::fs::symlink;

        let project = TestDir::new();
        let outside = TestDir::new();
        fs::write(outside.0.join("instructions"), "outside").unwrap();
        symlink(outside.0.join("instructions"), project.0.join("AGENTS.md")).unwrap();

        assert!(ProjectContext::load(&project.0)
            .unwrap_err()
            .to_string()
            .contains("outside the project root"));
    }
}
