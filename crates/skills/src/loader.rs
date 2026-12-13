//! Load one `SKILL.md` file, including its frontmatter and instruction body.

use crate::frontmatter::parse_frontmatter;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// Maximum size of a `SKILL.md` file, in bytes.
pub const MAX_SKILL_FILE_BYTES: u64 = 512 * 1024;

/// A parsed skill file: metadata plus its instruction body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub disabled: bool,
    pub body: String,
}

/// Errors returned while reading or parsing a skill.
#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    #[error("invalid skill at {}: {message}", path.display())]
    Invalid { path: PathBuf, message: String },
    #[error("skill file not found: {}", path.display())]
    Missing { path: PathBuf },
    #[error("skill file is too large: {} bytes (limit {limit})", size, limit = MAX_SKILL_FILE_BYTES)]
    TooLarge { path: PathBuf, size: u64 },
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("skill '{name}' at {} now has name '{actual}'; update the index or the file", path.display())]
    Stale {
        name: String,
        path: PathBuf,
        actual: String,
    },
    #[error("unknown skill '{name}'{available}")]
    Unknown { name: String, available: String },
    #[error("skill '{name}' is disabled (disable-model-invocation: true)")]
    Disabled { name: String },
}

/// Read and parse a skill file. The caller owns any error mapping.
pub fn parse_skill_file(path: &Path) -> Result<Skill, SkillError> {
    let metadata = fs::metadata(path).map_err(|source| match source.kind() {
        ErrorKind::NotFound => SkillError::Missing {
            path: path.to_path_buf(),
        },
        _ => SkillError::Read {
            path: path.to_path_buf(),
            source,
        },
    })?;
    if !metadata.is_file() {
        return Err(SkillError::Invalid {
            path: path.to_path_buf(),
            message: "not a regular file".to_string(),
        });
    }
    if metadata.len() > MAX_SKILL_FILE_BYTES {
        return Err(SkillError::TooLarge {
            path: path.to_path_buf(),
            size: metadata.len(),
        });
    }

    let bytes = fs::read(path).map_err(|source| SkillError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let text = String::from_utf8(bytes).map_err(|_| SkillError::Invalid {
        path: path.to_path_buf(),
        message: "file is not valid UTF-8".to_string(),
    })?;
    parse_skill_text(path, &text)
}

pub(crate) fn parse_skill_text(path: &Path, text: &str) -> Result<Skill, SkillError> {
    let (frontmatter, body) = parse_frontmatter(text).map_err(|message| SkillError::Invalid {
        path: path.to_path_buf(),
        message,
    })?;

    Ok(Skill {
        name: frontmatter.name,
        description: frontmatter.description,
        path: path.to_path_buf(),
        disabled: frontmatter.disable_model_invocation,
        body,
    })
}
