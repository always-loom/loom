//! Extract bundled skill packages into Nonius's data directory.

use crate::SkillError;
use std::path::Path;

include!(concat!(env!("OUT_DIR"), "/builtin_skills.rs"));

/// Install the bundled skill tree, updating files when Nonius ships a newer copy.
pub fn install_builtin_skills(root: impl AsRef<Path>) -> Result<(), SkillError> {
    let root = root.as_ref();
    for (relative, contents) in BUILTIN_SKILL_FILES {
        let path = root.join(relative);
        if std::fs::read(&path).is_ok_and(|existing| existing == *contents) {
            continue;
        }
        let parent = path.parent().ok_or_else(|| SkillError::Invalid {
            path: path.clone(),
            message: "built-in skill path has no parent".to_string(),
        })?;
        std::fs::create_dir_all(parent).map_err(|source| SkillError::Read {
            path: parent.to_path_buf(),
            source,
        })?;
        std::fs::write(&path, contents).map_err(|source| SkillError::Read { path, source })?;
    }
    Ok(())
}
