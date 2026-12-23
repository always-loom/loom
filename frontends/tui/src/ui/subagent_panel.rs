#![cfg_attr(not(test), allow(dead_code))]
//! Compact subagent activity strip widget.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::theme::Theme;

/// Lifecycle status of a subagent task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Done,
    Error,
}

/// Display entry for a subagent in the activity strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentEntry {
    pub id: String,
    pub name: String,
    pub status: SubagentStatus,
    pub elapsed_secs: u64,
}

/// Formats elapsed seconds into a compact human-readable duration.
pub fn format_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        let mins = secs / 60;
        let rem = secs % 60;
        format!("{mins}m {rem}s")
    }
}

/// Returns the height required for the subagent panel.
pub fn panel_height(entries: &[SubagentEntry]) -> u16 {
    if entries.is_empty() {
        0
    } else {
        1
    }
}

/// Renders a compact one-line strip of active subagents.
/// No-op when `entries` is empty or `area.height == 0`.
pub fn render_subagent_panel(
    frame: &mut Frame,
    area: Rect,
    entries: &[SubagentEntry],
    spinner_frame: &str,
    theme: &Theme,
) {
    if entries.is_empty() || area.height == 0 {
        return;
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" │ ", theme.muted));
        }

        let (glyph, style) = match entry.status {
            SubagentStatus::Running => (spinner_frame.to_string(), theme.border_focused),
            SubagentStatus::Done => ("✓".to_string(), theme.badge_trusted),
            SubagentStatus::Error => ("✗".to_string(), theme.error),
        };

        let label = if entry.name.is_empty() {
            entry.id.clone()
        } else {
            entry.name.clone()
        };

        spans.push(Span::styled(glyph, style));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(label, theme.title));
        spans.push(Span::styled(
            format!(" {}", format_elapsed(entry.elapsed_secs)),
            theme.muted,
        ));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render_to_string(
        width: u16,
        height: u16,
        entries: &[SubagentEntry],
        spinner: &str,
    ) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal init");
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_subagent_panel(frame, area, entries, spinner, &Theme::default());
            })
            .expect("draw");
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn empty_entries_have_zero_height_and_noop_render() {
        assert_eq!(panel_height(&[]), 0);
        let rendered = render_to_string(40, 1, &[], "⠋");
        assert!(rendered.trim().is_empty());
    }

    #[test]
    fn format_elapsed_seconds_and_minutes() {
        assert_eq!(format_elapsed(4), "4s");
        assert_eq!(format_elapsed(59), "59s");
        assert_eq!(format_elapsed(60), "1m 0s");
        assert_eq!(format_elapsed(72), "1m 12s");
    }

    #[test]
    fn renders_running_done_and_error_subagents() {
        let entries = vec![
            SubagentEntry {
                id: "s1".to_string(),
                name: "builder".to_string(),
                status: SubagentStatus::Running,
                elapsed_secs: 4,
            },
            SubagentEntry {
                id: "s2".to_string(),
                name: "tests".to_string(),
                status: SubagentStatus::Done,
                elapsed_secs: 72,
            },
            SubagentEntry {
                id: "s3".to_string(),
                name: String::new(),
                status: SubagentStatus::Error,
                elapsed_secs: 15,
            },
        ];

        assert_eq!(panel_height(&entries), 1);
        let rendered = render_to_string(80, 1, &entries, "⠋");
        assert!(rendered.contains("⠋ builder 4s"), "got: {rendered}");
        assert!(rendered.contains("✓ tests 1m 12s"), "got: {rendered}");
        assert!(rendered.contains("✗ s3 15s"), "got: {rendered}");
    }
}
