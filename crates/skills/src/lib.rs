//! Loader for `SKILL.md` files: frontmatter parsing, indexing, and on-demand content.

pub mod frontmatter;
pub mod index;
pub mod loader;

pub use frontmatter::Frontmatter;
pub use index::{SkillEntry, SkillIndex, SkillRoot, SkillSource, SkillWarning};
pub use loader::{parse_skill_file, Skill, SkillError};
