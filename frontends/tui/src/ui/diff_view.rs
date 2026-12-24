//! Reusable inline/unified diff viewer with hunk parsing, line numbers, and per-hunk approval.

#![allow(dead_code)]

use crossterm::event::KeyCode;
use ratatui::text::{Line, Span};

use crate::theme::Theme;

/// Classification of a single line within a unified diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Header,
    HunkHeader,
    Context,
    Added,
    Removed,
}

/// A parsed line from a unified diff along with optional old/new line numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub content: String,
}

/// A single unified diff hunk and its per-hunk approval decision.
///
/// `approved` is `None` while pending, `Some(true)` when accepted, and
/// `Some(false)` when rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
    pub approved: Option<bool>,
}

/// Interactive state for an inline unified diff view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineDiffState {
    pub file_headers: Vec<String>,
    pub hunks: Vec<DiffHunk>,
    pub selected: usize,
}

impl InlineDiffState {
    /// Parses a unified diff string into file headers and hunks with line numbers.
    pub fn parse(diff: &str) -> Self {
        let mut file_headers = Vec::new();
        let mut hunks: Vec<DiffHunk> = Vec::new();
        let mut old_line: usize = 0;
        let mut new_line: usize = 0;

        for raw in diff.lines() {
            if raw.starts_with("@@") {
                if let Some((parsed_old, parsed_new)) = parse_hunk_header(raw) {
                    old_line = parsed_old;
                    new_line = parsed_new;
                }
                hunks.push(DiffHunk {
                    header: raw.to_string(),
                    lines: Vec::new(),
                    approved: None,
                });
                continue;
            }

            if let Some(current) = hunks.last_mut() {
                if let Some(content) = raw.strip_prefix('+') {
                    current.lines.push(DiffLine {
                        kind: DiffLineKind::Added,
                        old_line: None,
                        new_line: Some(new_line),
                        content: content.to_string(),
                    });
                    new_line += 1;
                } else if let Some(content) = raw.strip_prefix('-') {
                    current.lines.push(DiffLine {
                        kind: DiffLineKind::Removed,
                        old_line: Some(old_line),
                        new_line: None,
                        content: content.to_string(),
                    });
                    old_line += 1;
                } else if let Some(content) = raw.strip_prefix(' ') {
                    current.lines.push(DiffLine {
                        kind: DiffLineKind::Context,
                        old_line: Some(old_line),
                        new_line: Some(new_line),
                        content: content.to_string(),
                    });
                    old_line += 1;
                    new_line += 1;
                } else if raw.starts_with('\\') {
                    // "\ No newline at end of file" metadata line; preserve without advancing counters.
                    current.lines.push(DiffLine {
                        kind: DiffLineKind::Header,
                        old_line: None,
                        new_line: None,
                        content: raw.to_string(),
                    });
                } else {
                    current.lines.push(DiffLine {
                        kind: DiffLineKind::Context,
                        old_line: Some(old_line),
                        new_line: Some(new_line),
                        content: raw.to_string(),
                    });
                    old_line += 1;
                    new_line += 1;
                }
            } else if raw.starts_with("---") || raw.starts_with("+++") || !raw.is_empty() {
                file_headers.push(raw.to_string());
            }
        }

        Self {
            file_headers,
            hunks,
            selected: 0,
        }
    }

    /// Toggles the approval state of the currently selected hunk.
    ///
    /// `None` or `Some(false)` becomes `Some(true)`; `Some(true)` becomes `Some(false)`.
    pub fn toggle_current(&mut self) {
        if let Some(hunk) = self.hunks.get_mut(self.selected) {
            hunk.approved = match hunk.approved {
                Some(true) => Some(false),
                Some(false) | None => Some(true),
            };
        }
    }

    /// Marks every hunk as accepted (`Some(true)`).
    pub fn accept_all(&mut self) {
        for hunk in &mut self.hunks {
            hunk.approved = Some(true);
        }
    }

    /// Marks every hunk as rejected (`Some(false)`).
    pub fn reject_all(&mut self) {
        for hunk in &mut self.hunks {
            hunk.approved = Some(false);
        }
    }

    /// Moves selection to the next hunk, clamping at the end.
    pub fn next_hunk(&mut self) {
        if self.hunks.is_empty() {
            self.selected = 0;
        } else if self.selected + 1 < self.hunks.len() {
            self.selected += 1;
        }
    }

    /// Moves selection to the previous hunk, clamping at the start.
    pub fn prev_hunk(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// Handles navigation and approval keys. Returns `true` if the key was consumed.
    pub fn handle_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char(' ') => {
                self.toggle_current();
                true
            }
            KeyCode::Char('a') => {
                self.accept_all();
                true
            }
            KeyCode::Char('d') => {
                self.reject_all();
                true
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.next_hunk();
                true
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.prev_hunk();
                true
            }
            _ => false,
        }
    }

    /// Returns the indices of all hunks currently marked `Some(true)`.
    pub fn approved_indices(&self) -> Vec<usize> {
        self.hunks
            .iter()
            .enumerate()
            .filter_map(|(idx, hunk)| (hunk.approved == Some(true)).then_some(idx))
            .collect()
    }
}

/// Parses `@@ -old_start[,old_count] +new_start[,new_count] @@` into `(old_start, new_start)`.
fn parse_hunk_header(header: &str) -> Option<(usize, usize)> {
    let rest = header.strip_prefix("@@")?.trim_start();
    let end = rest.find("@@")?;
    let range_part = rest[..end].trim();
    let mut parts = range_part.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse().ok()?;
    let new_start = new_part.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

fn format_line_number(num: Option<usize>, width: usize) -> String {
    match num {
        Some(n) => format!("{n:>width$}"),
        None => " ".repeat(width),
    }
}

/// Renders an [`InlineDiffState`] into styled ratatui [`Line`]s with line numbers and badges.
pub fn render_inline_diff(state: &InlineDiffState, theme: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();

    for header in &state.file_headers {
        out.push(Line::from(Span::styled(header.clone(), theme.heading)));
    }

    let max_line = state
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .flat_map(|l| [l.old_line, l.new_line])
        .flatten()
        .max()
        .unwrap_or(0);
    let width = max_line.to_string().len().max(1);

    for (idx, hunk) in state.hunks.iter().enumerate() {
        let is_selected = idx == state.selected;
        let indicator = if is_selected { "› " } else { "  " };
        let (badge, badge_style) = match hunk.approved {
            Some(true) => ("[✓]", theme.diff_add),
            Some(false) => ("[✗]", theme.diff_remove),
            None => ("[·]", theme.muted),
        };
        let indicator_style = if is_selected {
            theme.border_focused
        } else {
            theme.muted
        };
        let header_style = if is_selected {
            theme.border_focused
        } else {
            theme.heading
        };

        out.push(Line::from(vec![
            Span::styled(indicator.to_string(), indicator_style),
            Span::styled(badge.to_string(), badge_style),
            Span::raw(" "),
            Span::styled(hunk.header.clone(), header_style),
        ]));

        for line in &hunk.lines {
            let gutter = format!(
                "{}  {} │ ",
                format_line_number(line.old_line, width),
                format_line_number(line.new_line, width)
            );
            let (prefix, style) = match line.kind {
                DiffLineKind::Added => ("+", theme.diff_add),
                DiffLineKind::Removed => ("-", theme.diff_remove),
                DiffLineKind::Context => (" ", theme.notice),
                DiffLineKind::Header | DiffLineKind::HunkHeader => (" ", theme.muted),
            };
            out.push(Line::from(vec![
                Span::styled(gutter, theme.muted),
                Span::styled(format!("{prefix}{}", line.content), style),
            ]));
        }
    }

    out
}

/// An inline review comment attached to a specific file, hunk, and optional line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineComment {
    pub file: String,
    pub hunk_index: usize,
    pub line: Option<usize>,
    pub body: String,
}

/// Multi-file interactive code review state built on [`InlineDiffState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeReviewState {
    pub files: Vec<(String, InlineDiffState)>,
    pub active_file: usize,
    pub comments: Vec<InlineComment>,
}

impl CodeReviewState {
    /// Parses a single- or multi-file unified diff into per-file review states.
    pub fn parse_multi_file(diff: &str) -> Self {
        let mut sections: Vec<(String, String)> = Vec::new();
        let mut current_name = String::from("patch");
        let mut current_buf = String::new();
        let mut old_remaining: usize = 0;
        let mut new_remaining: usize = 0;

        for line in diff.lines() {
            let in_hunk = old_remaining > 0 || new_remaining > 0;
            if in_hunk {
                if line.starts_with('+') {
                    new_remaining = new_remaining.saturating_sub(1);
                } else if line.starts_with('-') {
                    old_remaining = old_remaining.saturating_sub(1);
                } else if line.starts_with(' ') {
                    old_remaining = old_remaining.saturating_sub(1);
                    new_remaining = new_remaining.saturating_sub(1);
                } else if line.starts_with('\\') {
                    // "\ No newline at end of file" does not consume hunk lines.
                } else {
                    old_remaining = 0;
                    new_remaining = 0;
                }
                current_buf.push_str(line);
                current_buf.push('\n');
                continue;
            }

            if let Some((old_c, new_c)) = parse_hunk_counts(line) {
                old_remaining = old_c;
                new_remaining = new_c;
                current_buf.push_str(line);
                current_buf.push('\n');
                continue;
            }

            let is_git_header = line.starts_with("diff --git ");
            let is_file_start =
                line.starts_with("--- ") && !current_buf.is_empty() && current_buf.contains("@@");
            if (is_git_header || is_file_start) && !current_buf.is_empty() {
                sections.push((current_name.clone(), std::mem::take(&mut current_buf)));
            }
            if is_git_header {
                if let Some(parsed) = parse_git_diff_dest(line) {
                    current_name = parsed;
                }
            } else if let Some(path) = line.strip_prefix("+++ ") {
                let clean = path.trim().trim_matches('"');
                let clean = clean.strip_prefix("b/").unwrap_or(clean);
                if clean != "/dev/null" && !clean.is_empty() {
                    current_name = clean.to_owned();
                }
            } else if let Some(path) = line.strip_prefix("--- ") {
                let clean = path.trim().trim_matches('"');
                let clean = clean.strip_prefix("a/").unwrap_or(clean);
                if clean != "/dev/null" && !clean.is_empty() && current_name == "patch" {
                    current_name = clean.to_owned();
                }
            }
            current_buf.push_str(line);
            current_buf.push('\n');
        }
        if !current_buf.trim().is_empty() {
            sections.push((current_name, current_buf));
        }

        let files = sections
            .into_iter()
            .map(|(name, body)| (name, InlineDiffState::parse(&body)))
            .collect();

        Self {
            files,
            active_file: 0,
            comments: Vec::new(),
        }
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn next_file(&mut self) {
        if self.active_file + 1 < self.files.len() {
            self.active_file += 1;
        }
    }

    pub fn prev_file(&mut self) {
        self.active_file = self.active_file.saturating_sub(1);
    }

    pub fn active_file_name(&self) -> Option<&str> {
        self.files.get(self.active_file).map(|(n, _)| n.as_str())
    }

    pub fn active_diff_mut(&mut self) -> Option<&mut InlineDiffState> {
        self.files.get_mut(self.active_file).map(|(_, d)| d)
    }

    /// Attach an inline comment to the active file's hunk (and optional line number).
    /// Returns `false` if the comment is empty, there is no active file, or `hunk_index` is out of range.
    pub fn add_comment(
        &mut self,
        hunk_index: usize,
        line: Option<usize>,
        body: impl Into<String>,
    ) -> bool {
        let body = body.into();
        let trimmed = body.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some((file, diff)) = self.files.get(self.active_file) else {
            return false;
        };
        let Some(hunk) = diff.hunks.get(hunk_index) else {
            return false;
        };
        if let Some(target_line) = line {
            let exists_in_hunk = hunk
                .lines
                .iter()
                .any(|l| l.old_line == Some(target_line) || l.new_line == Some(target_line));
            if !exists_in_hunk {
                return false;
            }
        }
        self.comments.push(InlineComment {
            file: file.clone(),
            hunk_index,
            line,
            body: trimmed.to_owned(),
        });
        true
    }

    pub fn comments_for_active_file(&self) -> Vec<&InlineComment> {
        let Some(name) = self.active_file_name() else {
            return Vec::new();
        };
        self.comments.iter().filter(|c| c.file == name).collect()
    }

    /// Build a targeted follow-up prompt containing all inline comments and rejected hunks.
    pub fn build_fix_request(&self) -> Option<String> {
        let mut lines = Vec::new();
        for (file, diff) in &self.files {
            for (idx, hunk) in diff.hunks.iter().enumerate() {
                if hunk.approved == Some(false) {
                    lines.push(format!("- {file} hunk #{idx} ({}): REJECTED", hunk.header));
                }
            }
        }
        for c in &self.comments {
            let loc = match c.line {
                Some(line) => format!("{}:{} (hunk #{})", c.file, line, c.hunk_index),
                None => format!("{} (hunk #{})", c.file, c.hunk_index),
            };
            lines.push(format!("- {loc}: {}", c.body));
        }
        if lines.is_empty() {
            None
        } else {
            Some(format!(
                "Please revise the proposed changes to address these review notes:\n{}",
                lines.join("\n")
            ))
        }
    }
}

/// Extract destination path from `diff --git a/... b/...`, handling spaces.
fn parse_git_diff_dest(line: &str) -> Option<String> {
    let rest = line.strip_prefix("diff --git ")?;
    if let Some((_, b_part)) = rest.rsplit_once(" b/") {
        return Some(b_part.trim().trim_matches('"').to_owned());
    }
    rest.split_whitespace().last().map(|s| {
        s.strip_prefix("b/")
            .unwrap_or(s)
            .trim_matches('"')
            .to_owned()
    })
}

/// Parse `@@ -old_start[,old_count] +new_start[,new_count] @@` into `(old_count, new_count)`.
fn parse_hunk_counts(header: &str) -> Option<(usize, usize)> {
    let rest = header.strip_prefix("@@")?.trim_start();
    let end = rest.find("@@")?;
    let range_part = rest[..end].trim();
    let mut parts = range_part.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_count = old_part
        .split_once(',')
        .map(|(_, c)| c.parse().ok())
        .unwrap_or(Some(1))?;
    let new_count = new_part
        .split_once(',')
        .map(|(_, c)| c.parse().ok())
        .unwrap_or(Some(1))?;
    Some((old_count, new_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DIFF: &str = "\
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,4 +1,5 @@
 fn alpha() {
-    let x = 1;
+    let x = 2;
+    let y = 3;
 }
@@ -10,3 +11,2 @@
 fn beta() {
-    old();
 }";

    #[test]
    fn parse_tracks_headers_and_line_numbers_across_hunks() {
        let state = InlineDiffState::parse(SAMPLE_DIFF);
        assert_eq!(
            state.file_headers,
            vec!["--- a/src/lib.rs", "+++ b/src/lib.rs"]
        );
        assert_eq!(state.hunks.len(), 2);
        assert_eq!(state.selected, 0);

        let h0 = &state.hunks[0];
        assert_eq!(h0.approved, None);
        assert_eq!(h0.lines.len(), 5);
        assert_eq!(
            h0.lines[0],
            DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(1),
                new_line: Some(1),
                content: "fn alpha() {".to_string(),
            }
        );
        assert_eq!(
            h0.lines[1],
            DiffLine {
                kind: DiffLineKind::Removed,
                old_line: Some(2),
                new_line: None,
                content: "    let x = 1;".to_string(),
            }
        );
        assert_eq!(
            h0.lines[2],
            DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(2),
                content: "    let x = 2;".to_string(),
            }
        );
        assert_eq!(
            h0.lines[3],
            DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(3),
                content: "    let y = 3;".to_string(),
            }
        );
        assert_eq!(
            h0.lines[4],
            DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(3),
                new_line: Some(4),
                content: "}".to_string(),
            }
        );

        let h1 = &state.hunks[1];
        assert_eq!(h1.lines[0].old_line, Some(10));
        assert_eq!(h1.lines[0].new_line, Some(11));
        assert_eq!(h1.lines[1].kind, DiffLineKind::Removed);
        assert_eq!(h1.lines[1].old_line, Some(11));
        assert_eq!(h1.lines[1].new_line, None);
        assert_eq!(h1.lines[2].old_line, Some(12));
        assert_eq!(h1.lines[2].new_line, Some(12));
    }

    #[test]
    fn key_controls_toggle_accept_reject_and_navigate() {
        let mut state = InlineDiffState::parse(SAMPLE_DIFF);
        assert!(state.approved_indices().is_empty());

        assert!(state.handle_key(KeyCode::Char(' ')));
        assert_eq!(state.hunks[0].approved, Some(true));
        assert_eq!(state.approved_indices(), vec![0]);

        assert!(state.handle_key(KeyCode::Char(' ')));
        assert_eq!(state.hunks[0].approved, Some(false));
        assert!(state.approved_indices().is_empty());

        assert!(state.handle_key(KeyCode::Char('j')));
        assert_eq!(state.selected, 1);
        assert!(state.handle_key(KeyCode::Down));
        assert_eq!(state.selected, 1);

        assert!(state.handle_key(KeyCode::Char('a')));
        assert_eq!(state.approved_indices(), vec![0, 1]);

        assert!(state.handle_key(KeyCode::Char('d')));
        assert!(state.approved_indices().is_empty());
        assert_eq!(state.hunks[0].approved, Some(false));
        assert_eq!(state.hunks[1].approved, Some(false));

        assert!(state.handle_key(KeyCode::Char('k')));
        assert_eq!(state.selected, 0);
        assert!(state.handle_key(KeyCode::Up));
        assert_eq!(state.selected, 0);

        assert!(!state.handle_key(KeyCode::Char('x')));
    }

    #[test]
    fn render_includes_line_numbers_badges_and_diff_colors() {
        let theme = Theme::default();
        let mut state = InlineDiffState::parse(SAMPLE_DIFF);
        state.hunks[0].approved = Some(true);
        state.hunks[1].approved = Some(false);

        let lines = render_inline_diff(&state, &theme);
        let rendered_text: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();

        assert!(rendered_text
            .iter()
            .any(|l| l.contains("› [✓] @@ -1,4 +1,5 @@")));
        assert!(rendered_text
            .iter()
            .any(|l| l.contains("  [✗] @@ -10,3 +11,2 @@")));
        assert!(rendered_text
            .iter()
            .any(|l| l.contains("│ -    let x = 1;")));
        assert!(rendered_text
            .iter()
            .any(|l| l.contains("│ +    let x = 2;")));

        let removed_line = lines
            .iter()
            .find(|l| {
                l.spans
                    .iter()
                    .any(|s| s.content.contains("-    let x = 1;"))
            })
            .unwrap();
        assert_eq!(removed_line.spans[1].style, theme.diff_remove);

        let added_line = lines
            .iter()
            .find(|l| {
                l.spans
                    .iter()
                    .any(|s| s.content.contains("+    let x = 2;"))
            })
            .unwrap();
        assert_eq!(added_line.spans[1].style, theme.diff_add);

        let pending_state = InlineDiffState::parse(SAMPLE_DIFF);
        let pending_lines = render_inline_diff(&pending_state, &theme);
        assert!(pending_lines
            .iter()
            .any(|l| l.spans.iter().any(|s| s.content == "[·]")));
    }

    #[test]
    fn code_review_supports_multi_file_comments_and_fix_request() {
        let multi = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,2 +1,2 @@
-let a = 1;
+let a = 2;
diff --git a/src/b.rs b/src/b.rs
--- a/src/b.rs
+++ b/src/b.rs
@@ -5,2 +5,2 @@
-let b = 3;
+let b = 4;
";
        let mut review = CodeReviewState::parse_multi_file(multi);
        assert_eq!(review.file_count(), 2);
        assert_eq!(review.active_file_name(), Some("src/a.rs"));
        assert!(review.build_fix_request().is_none());

        review.active_diff_mut().unwrap().hunks[0].approved = Some(true);
        review.add_comment(0, Some(1), "Use a named constant");
        assert_eq!(review.comments_for_active_file().len(), 1);

        review.next_file();
        assert_eq!(review.active_file_name(), Some("src/b.rs"));
        review.active_diff_mut().unwrap().hunks[0].approved = Some(false);
        review.add_comment(0, None, "Keep original value");

        let prompt = review.build_fix_request().unwrap();
        assert!(prompt.contains("src/a.rs:1"));
        assert!(prompt.contains("Use a named constant"));
        assert!(prompt.contains("src/b.rs hunk #0"));
        assert!(prompt.contains("REJECTED"));
        assert!(prompt.contains("Keep original value"));

        review.prev_file();
        assert_eq!(review.active_file_name(), Some("src/a.rs"));
    }

    #[test]
    fn code_review_handles_header_like_content_spaces_and_invalid_hunk_index() {
        let diff = "\
diff --git a/docs/my notes.md b/docs/my notes.md
--- a/docs/my notes.md
+++ b/docs/my notes.md
@@ -1,3 +1,3 @@
 --- not a header
-old line
++++ also not a header
";
        let mut review = CodeReviewState::parse_multi_file(diff);
        assert_eq!(review.file_count(), 1);
        assert_eq!(review.active_file_name(), Some("docs/my notes.md"));
        assert!(!review.add_comment(999, Some(1), "invalid hunk"));
        assert!(!review.add_comment(0, Some(999), "invalid line"));
        assert!(review.comments.is_empty());
        assert!(review.add_comment(0, Some(1), "valid note"));
        assert_eq!(review.comments.len(), 1);
    }
}
