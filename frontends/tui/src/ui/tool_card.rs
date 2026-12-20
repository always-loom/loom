#![cfg_attr(not(test), allow(dead_code))]
//! Collapsible tool call output card widget.

use ratatui::text::{Line, Span};

use crate::theme::Theme;

/// Execution status of a tool call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Ok,
    Err,
}

/// UI state for a single collapsible tool card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCardState {
    pub tool: String,
    pub target: String,
    pub status: ToolStatus,
    pub output: String,
    pub expanded: bool,
}

impl ToolCardState {
    /// Creates a new tool card collapsed by default.
    pub fn new(
        tool: impl Into<String>,
        target: impl Into<String>,
        status: ToolStatus,
        output: impl Into<String>,
    ) -> Self {
        Self {
            tool: tool.into(),
            target: target.into(),
            status,
            output: output.into(),
            expanded: false,
        }
    }

    /// Toggles the expanded state of the card.
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    /// Returns the number of lines in the tool output.
    pub fn line_count(&self) -> usize {
        if self.output.is_empty() {
            0
        } else {
            self.output.lines().count()
        }
    }

    /// Renders a compact one-line summary for this tool call.
    pub fn summary_line(&self, theme: &Theme) -> Line<'static> {
        let chevron = if self.expanded { "▾ " } else { "▸ " };
        let (badge, badge_style) = match self.status {
            ToolStatus::Running => ("⋯ ", theme.border_focused),
            ToolStatus::Ok => ("✓ ", theme.badge_trusted),
            ToolStatus::Err => ("✗ ", theme.error),
        };

        let mut spans = vec![
            Span::styled(chevron, theme.muted),
            Span::styled(badge, badge_style),
            Span::styled(self.tool.clone(), theme.title),
        ];

        if !self.target.is_empty() {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(self.target.clone(), theme.path_file));
        }

        let lines = self.line_count();
        if lines > 0 {
            let label = if lines == 1 {
                " (1 line)".to_string()
            } else {
                format!(" ({lines} lines)")
            };
            spans.push(Span::styled(label, theme.muted));
        }

        Line::from(spans)
    }

    /// Renders the summary line and, when expanded, indented output lines
    /// truncated to `max_body_lines`.
    pub fn render_lines(&self, theme: &Theme, max_body_lines: usize) -> Vec<Line<'static>> {
        let mut out = vec![self.summary_line(theme)];
        if !self.expanded {
            return out;
        }

        let total = self.line_count();
        if total == 0 {
            return out;
        }

        for line in self.output.lines().take(max_body_lines) {
            out.push(Line::from(vec![
                Span::styled("  ", theme.muted),
                Span::styled(line.to_string(), theme.code),
            ]));
        }

        if total > max_body_lines {
            let remaining = total - max_body_lines;
            let suffix = if remaining == 1 { "line" } else { "lines" };
            out.push(Line::from(Span::styled(
                format!("  … {remaining} more {suffix}"),
                theme.muted,
            )));
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>()
    }

    #[test]
    fn defaults_to_collapsed() {
        let card = ToolCardState::new(
            "read_file",
            "crates/core/src/lib.rs",
            ToolStatus::Ok,
            "a\nb\nc\nd\n",
        );
        assert!(!card.expanded);
        assert_eq!(card.line_count(), 4);
        let lines = card.render_lines(&Theme::default(), 10);
        assert_eq!(lines.len(), 1);
        assert!(line_text(&lines[0]).starts_with("▸ ✓ read_file"));
    }

    #[test]
    fn toggle_expands_and_collapses() {
        let mut card = ToolCardState::new("grep", "TODO", ToolStatus::Ok, "line1\nline2");
        assert!(!card.expanded);
        card.toggle();
        assert!(card.expanded);
        let expanded = card.render_lines(&Theme::default(), 10);
        assert_eq!(expanded.len(), 3);
        assert!(line_text(&expanded[0]).starts_with("▾ ✓ grep"));
        assert_eq!(line_text(&expanded[1]), "  line1");
        assert_eq!(line_text(&expanded[2]), "  line2");

        card.toggle();
        assert!(!card.expanded);
        let collapsed = card.render_lines(&Theme::default(), 10);
        assert_eq!(collapsed.len(), 1);
    }

    #[test]
    fn status_badges_running_ok_err() {
        let theme = Theme::default();
        let running = ToolCardState::new("cargo", "test", ToolStatus::Running, "");
        let ok = ToolCardState::new("read_file", "a.rs", ToolStatus::Ok, "fn main() {}");
        let err = ToolCardState::new("shell", "false", ToolStatus::Err, "exit 1");

        assert!(line_text(&running.summary_line(&theme)).starts_with("▸ ⋯ cargo test"));
        assert!(line_text(&ok.summary_line(&theme)).starts_with("▸ ✓ read_file a.rs (1 line)"));
        assert!(line_text(&err.summary_line(&theme)).starts_with("▸ ✗ shell false (1 line)"));
    }

    #[test]
    fn truncates_body_with_more_lines_footer() {
        let output = "l1\nl2\nl3\nl4\nl5";
        let mut card = ToolCardState::new("read_file", "big.rs", ToolStatus::Ok, output);
        card.toggle();
        let lines = card.render_lines(&Theme::default(), 2);
        assert_eq!(lines.len(), 4);
        assert_eq!(line_text(&lines[1]), "  l1");
        assert_eq!(line_text(&lines[2]), "  l2");
        assert_eq!(line_text(&lines[3]), "  … 3 more lines");
    }
}
