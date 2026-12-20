#![allow(dead_code)]

//! Subtle vertical scrollbar, percentage indicator, and floating
//! `↓ New messages` pill for scrollable chat viewports.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::theme::Theme;

/// Text rendered inside the floating new-messages indicator pill.
const NEW_MESSAGES_LABEL: &str = " ↓ New messages ";

/// Returns the current scroll position as a percentage in `0..=100`, or `None`
/// when all content fits within the viewport.
pub fn scroll_percent(offset: usize, total_lines: usize, viewport_height: usize) -> Option<u8> {
    if total_lines <= viewport_height || viewport_height == 0 {
        return None;
    }

    let max_offset = total_lines - viewport_height;
    let clamped = offset.min(max_offset) as u128;
    let denom = max_offset as u128;
    let pct = (clamped * 100 + denom / 2) / denom;
    Some(pct.min(100) as u8)
}

/// Renders a subtle vertical scrollbar thumb (`│`/`┃`) and compact percentage
/// label (`42%`) on the right edge of `area` when content exceeds `viewport_height`.
pub fn render_scrollbar_percent(
    frame: &mut Frame,
    area: Rect,
    offset: usize,
    total_lines: usize,
    viewport_height: usize,
    theme: &Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let Some(percent) = scroll_percent(offset, total_lines, viewport_height) else {
        return;
    };

    let track_x = area.right() - 1;
    let label = format!("{percent}%");
    let label_width = (label.width() as u16).min(area.width);
    let label_area = Rect {
        x: area.right() - label_width,
        y: area.bottom() - 1,
        width: label_width,
        height: 1,
    };

    if area.height >= 2 {
        let track_height = (area.height - 1) as usize;
        let max_offset = total_lines - viewport_height;
        let clamped_offset = offset.min(max_offset);

        let thumb_height = ((track_height * viewport_height) / total_lines)
            .max(1)
            .min(track_height);
        let max_thumb_start = track_height - thumb_height;
        let thumb_start = if max_thumb_start > 0 {
            (clamped_offset * max_thumb_start + max_offset / 2) / max_offset
        } else {
            0
        }
        .min(max_thumb_start);
        let thumb_end = thumb_start + thumb_height;

        let buf = frame.buffer_mut();
        for row in 0..track_height {
            let y = area.y + row as u16;
            let (symbol, style) = if row >= thumb_start && row < thumb_end {
                ("┃", theme.muted)
            } else {
                ("│", theme.border)
            };
            buf[(track_x, y)].set_symbol(symbol).set_style(style);
        }
    }

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(label, theme.muted))),
        label_area,
    );
}

/// Renders a centered `↓ New messages` pill along the bottom edge of `area`
/// when `visible` is true.
pub fn render_new_messages_pill(frame: &mut Frame, area: Rect, visible: bool, theme: &Theme) {
    if !visible || area.width == 0 || area.height == 0 {
        return;
    }

    let pill_width = (NEW_MESSAGES_LABEL.width() as u16).min(area.width);
    let pill_x = area.x + area.width.saturating_sub(pill_width) / 2;
    let pill_area = Rect {
        x: pill_x,
        y: area.bottom() - 1,
        width: pill_width,
        height: 1,
    };

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(NEW_MESSAGES_LABEL, theme.notice))),
        pill_area,
    );
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use super::*;

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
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
    fn scroll_percent_hidden_when_content_fits() {
        assert_eq!(scroll_percent(0, 10, 10), None);
        assert_eq!(scroll_percent(0, 5, 10), None);
        assert_eq!(scroll_percent(3, 5, 10), None);
        assert_eq!(scroll_percent(0, 10, 0), None);
        assert_eq!(scroll_percent(0, 110, 10), Some(0));
        assert_eq!(scroll_percent(50, 110, 10), Some(50));
        assert_eq!(scroll_percent(100, 110, 10), Some(100));
        assert_eq!(scroll_percent(200, 110, 10), Some(100));
    }

    #[test]
    fn render_scrollbar_shows_percentage_when_overflowing() {
        let theme = Theme::default();
        let backend = TestBackend::new(20, 6);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal
            .draw(|frame| {
                let area = frame.area();
                render_scrollbar_percent(frame, area, 42, 110, 10, &theme);
            })
            .unwrap();

        let rendered = buffer_text(&terminal);
        assert!(rendered.contains("42%"), "expected 42% in:\n{rendered}");
        assert!(
            rendered.contains('┃') || rendered.contains('│'),
            "expected scrollbar track/thumb in:\n{rendered}"
        );
    }

    #[test]
    fn render_new_messages_pill_toggles_visibility() {
        let theme = Theme::default();

        let mut hidden = Terminal::new(TestBackend::new(30, 4)).unwrap();
        hidden
            .draw(|frame| {
                render_new_messages_pill(frame, frame.area(), false, &theme);
            })
            .unwrap();
        assert!(!buffer_text(&hidden).contains("New messages"));

        let mut shown = Terminal::new(TestBackend::new(30, 4)).unwrap();
        shown
            .draw(|frame| {
                render_new_messages_pill(frame, frame.area(), true, &theme);
            })
            .unwrap();
        let text = buffer_text(&shown);
        assert!(
            text.contains("↓ New messages"),
            "expected pill text in:\n{text}"
        );
    }
}
