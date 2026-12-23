//! Ignore rules and safe broad-root guards for the workspace index.

use ::ignore::{Walk, WalkBuilder};
use std::path::Path;

pub const MAX_WALK_ENTRIES: usize = 50_000;
const BROAD_ROOT_MAX_DEPTH: usize = 3;
const HEAVY_NON_PROJECT_DIRS: &[&str] = &[".cache", ".cargo", ".local", "node_modules", "target"];

/// Return `true` when `root` is too broad for recursive indexing/watching
/// (e.g. filesystem root, `/home`, `/Users`, or any strict ancestor of `home`).
pub fn is_broad_root(root: &Path, home: Option<&Path>) -> bool {
    if root.parent().is_none() {
        return true;
    }
    if root == Path::new("/home") || root == Path::new("/Users") {
        return true;
    }
    if let Some(home) = home {
        if home != root && home.starts_with(root) {
            return true;
        }
    }
    false
}

pub(crate) fn user_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

pub fn walk(root: &Path) -> Walk {
    let broad = is_broad_root(root, user_home().as_deref());
    let has_git = root.join(".git").exists();
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(true)
        .add_custom_ignore_filename(".noniusignore")
        .follow_links(false);

    if broad {
        builder.max_depth(Some(BROAD_ROOT_MAX_DEPTH));
    }
    if broad || !has_git {
        builder.filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                if let Some(name) = entry.file_name().to_str() {
                    if HEAVY_NON_PROJECT_DIRS.contains(&name) {
                        return false;
                    }
                }
            }
            true
        });
    }
    builder.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn is_broad_root_detects_fs_root_home_parent_and_normal_project() {
        let home = Path::new("/home/alice");
        assert!(is_broad_root(Path::new("/"), Some(home)));
        assert!(is_broad_root(Path::new("/home"), Some(home)));
        assert!(is_broad_root(
            Path::new("/Users"),
            Some(Path::new("/Users/alice"))
        ));
        assert!(!is_broad_root(home, Some(home)));
        assert!(!is_broad_root(Path::new("/home/alice/project"), Some(home)));
    }

    #[test]
    fn walk_skips_heavy_dirs_outside_git_repo() {
        let dir = std::env::temp_dir().join(format!("nonius-ws-ignore-{}", std::process::id()));
        let heavy = dir.join("node_modules");
        fs::create_dir_all(&heavy).unwrap();
        fs::write(heavy.join("big.js"), "x").unwrap();
        fs::write(dir.join("main.rs"), "fn main() {}").unwrap();

        let files: Vec<String> = walk(&dir)
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_some_and(|ft| ft.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let _ = fs::remove_dir_all(&dir);
        assert!(files.contains(&"main.rs".to_owned()));
        assert!(!files.contains(&"big.js".to_owned()));
    }
}
