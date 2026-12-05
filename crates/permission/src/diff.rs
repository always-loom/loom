//! Pembentukan unified diff sederhana untuk ditampilkan sebelum approval.

use loom_protocol::{LoomError, Result};
use std::path::Path;

const MAX_DIFF_BYTES: usize = 1_000_000;
const MAX_DIFF_LINES: usize = 1_000;

pub fn unified_diff(path: &Path, before: &str, after: &str) -> Result<String> {
    if before == after {
        return Ok(String::new());
    }
    if before.len().saturating_add(after.len()) > MAX_DIFF_BYTES {
        return Err(diff_error("konten terlalu besar untuk pratinjau diff"));
    }
    let old = before.lines().collect::<Vec<_>>();
    let new = after.lines().collect::<Vec<_>>();
    if old.len().max(new.len()) > MAX_DIFF_LINES {
        return Err(diff_error(
            "jumlah baris terlalu besar untuk pratinjau diff",
        ));
    }

    let columns = new.len() + 1;
    let cells = (old.len() + 1).saturating_mul(columns);
    let mut lcs = vec![0_u32; cells];
    for old_index in (0..old.len()).rev() {
        for new_index in (0..new.len()).rev() {
            let index = old_index * columns + new_index;
            lcs[index] = if old[old_index] == new[new_index] {
                lcs[(old_index + 1) * columns + new_index + 1] + 1
            } else {
                lcs[(old_index + 1) * columns + new_index]
                    .max(lcs[old_index * columns + new_index + 1])
            };
        }
    }

    let mut changes = Vec::new();
    let (mut old_index, mut new_index) = (0, 0);
    while old_index < old.len() || new_index < new.len() {
        if old_index < old.len() && new_index < new.len() && old[old_index] == new[new_index] {
            changes.push(format!(" {}", old[old_index]));
            old_index += 1;
            new_index += 1;
        } else if old_index < old.len()
            && (new_index == new.len()
                || lcs[(old_index + 1) * columns + new_index]
                    >= lcs[old_index * columns + new_index + 1])
        {
            changes.push(format!("-{}", old[old_index]));
            old_index += 1;
        } else {
            changes.push(format!("+{}", new[new_index]));
            new_index += 1;
        }
    }

    let path = display_path(path);
    let mut output = format!(
        "--- a/{path}\n+++ b/{path}\n@@ -1,{} +1,{} @@\n",
        old.len(),
        new.len()
    );
    for line in changes {
        output.push_str(&line);
        output.push('\n');
    }
    Ok(output)
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn diff_error(message: &str) -> LoomError {
    LoomError::Tool {
        name: "permission_diff".into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_readable_diff_with_shared_context() {
        let diff = unified_diff(
            Path::new("src/main.rs"),
            "fn main() {\n    old();\n}\n",
            "fn main() {\n    new();\n}\n",
        )
        .unwrap();
        assert!(diff.starts_with("--- a/src/main.rs\n+++ b/src/main.rs\n"));
        assert!(diff.contains(" fn main() {"));
        assert!(diff.contains("-    old();"));
        assert!(diff.contains("+    new();"));
    }

    #[test]
    fn unchanged_content_has_no_diff_and_large_inputs_fail_clearly() {
        assert_eq!(
            unified_diff(Path::new("same.txt"), "same", "same").unwrap(),
            ""
        );
        let large = "x".repeat(MAX_DIFF_BYTES);
        assert!(unified_diff(Path::new("large.txt"), &large, "changed").is_err());
    }

    #[test]
    fn diff_path_cannot_inject_another_header() {
        let diff = unified_diff(Path::new("file\n+++ injected"), "old", "new").unwrap();
        assert!(diff.starts_with("--- a/file\\n+++ injected\n+++ b/file\\n+++ injected\n"));
    }
}
