//! Centered empty-state welcome banner with dynamic version, workspace path,
//! and quick keyboard/command tips.

use std::path::Path;

use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::theme::Theme;

/// Dynamic application version sourced directly from Cargo package metadata.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const WORDMARK: [&str; 3] = [
    "█▄ █ ▄▀▀▄ █▄ █ █ █  █ ▄▀▀▀",
    "█ ▀█ █  █ █ ▀█ █ █  █ ▀▀▀▄",
    "▀  ▀  ▀▀  ▀  ▀ ▀  ▀▀  ▀▀▀ ",
];

const TIPS: [(&str, &str); 4] = [
    ("@file", "attach context"),
    ("/mode", "switch mode"),
    ("Shift+Enter", "new line"),
    ("/help", "show commands"),
];

/// Builds the centered welcome banner text for the given viewport dimensions.
pub fn welcome_text(workspace: Option<&Path>, width: u16, height: u16, theme: &Theme) -> Text<'static> {
    if width == 0 || height == 0 {
        return Text::default();
    }

    let max_w = width as usize;
    let use_full = height >= 11 && width >= 34;
    let mut content: Vec<Line<'static>> = Vec::new();

    if use_full {
        let mark_style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        for row in WORDMARK {
            content.push(Line::from(Span::styled(row.to_owned(), mark_style)));
        }
        content.push(Line::from(vec![
            Span::styled("Nonius".to_owned(), theme.title),
            Span::styled(format!(" v{APP_VERSION}"), theme.muted),
        ]));
    } else {
        content.push(Line::from(vec![
            Span::styled("◆ ".to_owned(), Style::default().fg(Color::Cyan)),
            Span::styled("Nonius".to_owned(), theme.title),
            Span::styled(format!(" v{APP_VERSION}"), theme.muted),
        ]));
    }

    if let Some(ws) = workspace {
        let raw = ws.to_string_lossy();
        if !raw.is_empty() {
            let max_path_w = max_w.saturating_sub(2).max(1);
            let display = truncate_middle(&raw, max_path_w);
            if use_full && height >= 12 {
                content.push(Line::default());
            }
            content.push(Line::from(Span::styled(display, theme.muted)));
        }
    }

    if use_full {
        content.push(Line::default());
    }

    if height <= 4 {
        // Ultra-short fallback: pair tips onto two compact lines.
        let line1 = compact_tip_pair(TIPS[0], TIPS[1], max_w, theme);
        let line2 = compact_tip_pair(TIPS[2], TIPS[3], max_w, theme);
        content.push(line1);
        content.push(line2);
    } else {
        let tip_lines = build_tip_lines(max_w, theme);
        content.extend(tip_lines);
    }

    // Clamp total lines to viewport height if extremely short.
    if content.len() > height as usize {
        content.truncate(height as usize);
    }

    let top_pad = (height as usize).saturating_sub(content.len()) / 2;
    let mut lines = Vec::with_capacity(top_pad + content.len());
    for _ in 0..top_pad {
        lines.push(Line::default());
    }
    lines.extend(content);

    Text::from(lines)
}

/// Renders the centered welcome banner into `area`.
pub fn render_welcome(frame: &mut Frame, area: Rect, workspace: Option<&Path>, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let text = welcome_text(workspace, area.width, area.height, theme);
    frame.render_widget(Paragraph::new(text).alignment(Alignment::Center), area);
}

fn build_tip_lines(max_w: usize, theme: &Theme) -> Vec<Line<'static>> {
    let key_col = 13usize; // enough for "Shift+Enter" + 2 spaces
    let desc_max = TIPS
        .iter()
        .map(|(_, desc)| UnicodeWidthStr::width(*desc))
        .max()
        .unwrap_or(0);
    let block_w = key_col + desc_max;

    TIPS.iter()
        .map(|(key, desc)| {
            if max_w >= block_w {
                let key_pad = key_col.saturating_sub(UnicodeWidthStr::width(*key));
                let desc_pad = desc_max.saturating_sub(UnicodeWidthStr::width(*desc));
                Line::from(vec![
                    Span::styled(
                        (*key).to_owned(),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" ".repeat(key_pad)),
                    Span::styled(format!("{desc}{}", " ".repeat(desc_pad)), theme.notice),
                ])
            } else {
                let combined = format!("{key} {desc}");
                Line::from(Span::styled(
                    truncate_end(&combined, max_w),
                    theme.notice,
                ))
            }
        })
        .collect()
}

fn compact_tip_pair(
    left: (&str, &str),
    right: (&str, &str),
    max_w: usize,
    theme: &Theme,
) -> Line<'static> {
    let text = format!("{} {}  ·  {} {}", left.0, left.1, right.0, right.1);
    if UnicodeWidthStr::width(text.as_str()) <= max_w {
        Line::from(vec![
            Span::styled(
                left.0.to_owned(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {}  ·  ", left.1), theme.notice),
            Span::styled(
                right.0.to_owned(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {}", right.1), theme.notice),
        ])
    } else {
        let short = format!("{}  ·  {}", left.0, right.0);
        Line::from(Span::styled(truncate_end(&short, max_w), theme.notice))
    }
}

fn truncate_end(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_owned();
    }
    if max_width == 1 {
        return "…".to_owned();
    }
    let target = max_width - 1;
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let ch_w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + ch_w > target {
            break;
        }
        out.push(ch);
        used += ch_w;
    }
    out.push('…');
    out
}

fn truncate_middle(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max_width {
        return text.to_owned();
    }
    if max_width <= 3 {
        return truncate_end(text, max_width);
    }

    let budget = max_width - 1; // reserve 1 col for '…'
    let head_budget = budget / 2;
    let tail_budget = budget - head_budget;

    let mut head = String::new();
    let mut head_w = 0;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if head_w + w > head_budget {
            break;
        }
        head.push(ch);
        head_w += w;
    }

    let mut tail_rev = Vec::new();
    let mut tail_w = 0;
    for ch in text.chars().rev() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if tail_w + w > tail_budget {
            break;
        }
        tail_rev.push(ch);
        tail_w += w;
    }
    tail_rev.reverse();
    let tail: String = tail_rev.into_iter().collect();

    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render_to_string(workspace: Option<&Path>, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let theme = Theme::default();
        terminal
            .draw(|frame| render_welcome(frame, frame.area(), workspace, &theme))
            .expect("draw");
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn uses_dynamic_cargo_version_and_shows_tips() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        let ws = Path::new("/home/dev/project/nonius");
        let rendered = render_to_string(Some(ws), 80, 24);
        assert!(rendered.contains("Nonius"));
        assert!(rendered.contains(&format!("v{APP_VERSION}")));
        assert!(rendered.contains("/home/dev/project/nonius"));
        assert!(rendered.contains("@file"));
        assert!(rendered.contains("/mode"));
        assert!(rendered.contains("Shift+Enter"));
        assert!(rendered.contains("/help"));
    }

    #[test]
    fn narrow_and_short_viewports_render_cleanly() {
        let long_ws = Path::new("/very/deep/nested/workspace/directory/for/testing/truncation");
        let small = render_to_string(Some(long_ws), 60, 12);
        assert!(small.contains(&format!("v{APP_VERSION}")));
        assert!(small.contains("@file"));
        assert!(small.contains("/mode"));
        assert!(small.contains("Shift+Enter"));
        assert!(small.contains("/help"));

        let standard = render_to_string(Some(long_ws), 80, 24);
        assert!(standard.contains("Nonius"));
        assert!(standard.contains("…") || standard.contains("truncation"));
    }

    #[test]
    fn renders_without_workspace() {
        let rendered = render_to_string(None, 80, 24);
        assert!(rendered.contains("Nonius"));
        assert!(rendered.contains(&format!("v{APP_VERSION}")));
        assert!(rendered.contains("@file"));
        assert!(rendered.contains("/help"));
    }

    #[test]
    fn ultra_short_viewport_keeps_tips_and_version() {
        let rendered = render_to_string(None, 60, 4);
        assert!(rendered.contains(&format!("v{APP_VERSION}")));
        assert!(rendered.contains("@file"));
        assert!(rendered.contains("/mode"));
        assert!(rendered.contains("Shift+Enter"));
        assert!(rendered.contains("/help"));
    }
}
