//! Build a simple unified diff to display before approval.

use nonius_protocol::{NoniusError, Result};
use std::{ops::Range, path::Path};

const MAX_DIFF_BYTES: usize = 1_000_000;
const MAX_DIFF_LINES: usize = 1_000;

pub fn unified_diff(path: &Path, before: &str, after: &str) -> Result<String> {
    Ok(TextDiff::new(before, after)?.preview(path))
}

pub struct TextDiff<'a> {
    changes: Vec<(char, &'a str)>,
    hunks: Vec<Range<usize>>,
}

impl<'a> TextDiff<'a> {
    pub fn new(before: &'a str, after: &'a str) -> Result<Self> {
        if before == after {
            return Ok(Self {
                changes: Vec::new(),
                hunks: Vec::new(),
            });
        }
        if before.len().saturating_add(after.len()) > MAX_DIFF_BYTES {
            return Err(diff_error("content is too large for a diff preview"));
        }
        let old = before.split_inclusive('\n').collect::<Vec<_>>();
        let new = after.split_inclusive('\n').collect::<Vec<_>>();
        if old.len().max(new.len()) > MAX_DIFF_LINES {
            return Err(diff_error("too many lines for a diff preview"));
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
                changes.push((' ', old[old_index]));
                old_index += 1;
                new_index += 1;
            } else if old_index < old.len()
                && (new_index == new.len()
                    || lcs[(old_index + 1) * columns + new_index]
                        >= lcs[old_index * columns + new_index + 1])
            {
                changes.push(('-', old[old_index]));
                old_index += 1;
            } else {
                changes.push(('+', new[new_index]));
                new_index += 1;
            }
        }

        let mut hunks: Vec<Range<usize>> = Vec::new();
        for (index, (sign, _)) in changes.iter().enumerate() {
            if *sign == ' ' {
                continue;
            }
            let start = index.saturating_sub(3);
            let end = changes.len().min(index + 4);
            if let Some(previous) = hunks.last_mut().filter(|previous| previous.end >= start) {
                previous.end = end;
            } else {
                hunks.push(start..end);
            }
        }
        Ok(Self { changes, hunks })
    }

    pub fn preview(&self, path: &Path) -> String {
        if self.hunks.is_empty() {
            return String::new();
        }
        let path = display_path(path);
        let mut output = format!("--- a/{path}\n+++ b/{path}\n");
        for hunk in &self.hunks {
            let prefix = &self.changes[..hunk.start];
            let lines = &self.changes[hunk.clone()];
            let old_before = prefix.iter().filter(|(sign, _)| *sign != '+').count();
            let new_before = prefix.iter().filter(|(sign, _)| *sign != '-').count();
            let old_len = lines.iter().filter(|(sign, _)| *sign != '+').count();
            let new_len = lines.iter().filter(|(sign, _)| *sign != '-').count();
            let old_start = old_before + usize::from(old_len != 0);
            let new_start = new_before + usize::from(new_len != 0);
            output.push_str(&format!(
                "@@ -{old_start},{old_len} +{new_start},{new_len} @@\n"
            ));
            for (sign, line) in lines {
                output.push(*sign);
                output.push_str(line);
                if !line.ends_with('\n') {
                    output.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
        output
    }

    pub fn is_selectable(&self) -> bool {
        self.hunks.len() > 1
    }

    pub fn apply_hunks(&self, selected: &[usize]) -> Result<String> {
        if selected.is_empty() || selected.iter().any(|index| *index >= self.hunks.len()) {
            return Err(diff_error("no valid diff hunks were selected"));
        }
        let mut included = vec![false; self.changes.len()];
        for index in selected {
            included[self.hunks[*index].clone()].fill(true);
        }
        let mut output = String::new();
        for ((sign, line), included) in self.changes.iter().zip(included) {
            match sign {
                ' ' => output.push_str(line),
                '+' if included => output.push_str(line),
                '-' if !included => output.push_str(line),
                _ => {}
            }
        }
        Ok(output)
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn diff_error(message: &str) -> NoniusError {
    NoniusError::Tool {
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
    fn applies_only_selected_hunks_and_preserves_line_endings() {
        let middle = "context\r\n".repeat(8);
        let before = format!("first\r\n{middle}last");
        let after = format!("changed\r\n{middle}updated\r\n");
        let diff = TextDiff::new(&before, &after).unwrap();
        assert_eq!(
            diff.preview(Path::new("notes.txt"))
                .matches("\n@@ -")
                .count(),
            2
        );
        assert_eq!(
            diff.apply_hunks(&[1]).unwrap(),
            format!("first\r\n{middle}updated\r\n")
        );
        assert_eq!(diff.apply_hunks(&[0, 1]).unwrap(), after);
        assert!(diff.apply_hunks(&[]).is_err());
        assert!(diff.apply_hunks(&[2]).is_err());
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
