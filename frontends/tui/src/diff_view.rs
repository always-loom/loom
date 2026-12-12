//! Styled unified-diff lines for the approval dialog.

use crate::theme::Theme;
use ratatui::text::{Line, Span};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HunkReview {
    starts: Vec<usize>,
    included: Vec<bool>,
    current: usize,
    pub active: bool,
}

impl HunkReview {
    pub fn new(diff: &str) -> Option<Self> {
        let starts = diff
            .match_indices("\n@@ -")
            .map(|(index, _)| index + 1)
            .collect::<Vec<_>>();
        (starts.len() > 1).then(|| Self {
            included: vec![true; starts.len()],
            starts,
            current: 0,
            active: false,
        })
    }

    pub fn preview<'a>(&self, diff: &'a str) -> &'a str {
        &diff[self.starts[self.current]
            ..self
                .starts
                .get(self.current + 1)
                .copied()
                .unwrap_or(diff.len())]
    }

    pub fn label(&self) -> String {
        let state = if self.included[self.current] {
            "included"
        } else {
            "excluded"
        };
        let count = self.included.iter().filter(|selected| **selected).count();
        format!(
            "Hunk {}/{} · {state} · {count} selected",
            self.current + 1,
            self.starts.len()
        )
    }

    pub fn advance(&mut self, next: bool) {
        self.current = if next {
            (self.current + 1).min(self.starts.len() - 1)
        } else {
            self.current.saturating_sub(1)
        };
    }

    pub fn toggle(&mut self) {
        self.included[self.current] = !self.included[self.current];
    }

    pub fn selected(&self) -> Vec<usize> {
        self.included
            .iter()
            .enumerate()
            .filter_map(|(index, included)| included.then_some(index))
            .collect()
    }
}

/// Convert a unified diff into styled lines, keeping the first `max_lines`.
pub fn lines(diff: &str, theme: &Theme, max_lines: usize) -> Vec<Line<'static>> {
    let all = diff.lines().collect::<Vec<_>>();
    if all.len() <= max_lines {
        return all
            .into_iter()
            .map(|line| styled_line(line, theme))
            .collect();
    }
    let shown = max_lines.saturating_sub(1);
    let mut lines = all
        .iter()
        .take(shown)
        .map(|line| styled_line(line, theme))
        .collect::<Vec<_>>();
    lines.push(Line::from(Span::styled(
        format!("… {} more diff lines", all.len() - shown),
        theme.muted,
    )));
    lines
}

fn styled_line(line: &str, theme: &Theme) -> Line<'static> {
    let style = if line.starts_with("+++") || line.starts_with("---") {
        theme.heading
    } else if line.starts_with("@@") {
        theme.title
    } else if line.starts_with('+') {
        theme.diff_add
    } else if line.starts_with('-') {
        theme.diff_remove
    } else {
        theme.assistant
    };
    Line::from(Span::styled(
        line.replace(|ch: char| ch.is_control() && ch != '\t', "�"),
        style,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn styles_headers_hunks_additions_and_deletions() {
        let theme = Theme::default();
        let lines = lines(
            "--- a/file\n+++ b/file\n@@ -1,1 +1,1 @@\n-old\n+new\n same\n",
            &theme,
            10,
        );
        assert_eq!(lines[0].spans[0].style, theme.heading);
        assert_eq!(lines[2].spans[0].style, theme.title);
        assert_eq!(lines[3].spans[0].style.fg, Some(Color::Red));
        assert_eq!(lines[4].spans[0].style.fg, Some(Color::Green));
        assert_eq!(lines[5].spans[0].style, theme.assistant);
    }

    #[test]
    fn truncates_long_diffs_with_a_marker() {
        let theme = Theme::default();
        let diff = (0..20)
            .map(|index| format!("+line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let lines = lines(&diff, &theme, 4);
        assert_eq!(lines.len(), 4);
        assert!(lines[3].spans[0].content.contains("17 more diff lines"));
    }
}
