//! Shared navigation and rendering for modal list dialogs.

use crate::{diff_view, keymap::KeyAction, theme::Theme};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};

const MAX_VISIBLE_ITEMS: usize = 8;
const MAX_DIFF_LINES: usize = 14;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DialogState {
    selected: usize,
    len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogAction {
    None,
    Select,
    Cancel,
}

impl DialogState {
    pub fn new(len: usize, selected: usize) -> Self {
        Self {
            selected: if len == 0 { 0 } else { selected.min(len - 1) },
            len,
        }
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn handle_key(&mut self, action: KeyAction) -> DialogAction {
        match action {
            KeyAction::Up => {
                self.selected = self.selected.saturating_sub(1);
                DialogAction::None
            }
            KeyAction::Down => {
                if self.len > 0 {
                    self.selected = (self.selected + 1).min(self.len - 1);
                }
                DialogAction::None
            }
            KeyAction::Newline | KeyAction::Submit if self.len > 0 => DialogAction::Select,
            KeyAction::Newline | KeyAction::Submit => DialogAction::None,
            KeyAction::Escape | KeyAction::ControlC => DialogAction::Cancel,
            _ => DialogAction::None,
        }
    }
}

/// Draw a centered, selectable list over `area`.
pub fn render_list(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    hint: &str,
    items: &[String],
    selected: usize,
    theme: &Theme,
) {
    render_list_with_error(frame, area, title, hint, items, selected, None, theme);
}

/// Draw a centered, selectable list with an optional error line at the bottom.
#[allow(clippy::too_many_arguments)]
pub fn render_list_with_error(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    hint: &str,
    items: &[String],
    selected: usize,
    error: Option<&str>,
    theme: &Theme,
) {
    let visible = items.len().clamp(1, MAX_VISIBLE_ITEMS);
    let error_lines = u16::from(error.is_some());
    let height = (visible as u16 + 3 + error_lines).min(area.height);
    let rect = centered(area, 72, height);
    frame.render_widget(Clear, rect);

    let mut lines = vec![Line::from(Span::styled(hint.to_owned(), theme.muted))];
    if items.is_empty() {
        lines.push(Line::from(Span::styled("Nothing to show.", theme.muted)));
    } else {
        let start = selected.saturating_add(1).saturating_sub(MAX_VISIBLE_ITEMS);
        for (index, item) in items.iter().enumerate().skip(start).take(MAX_VISIBLE_ITEMS) {
            let (prefix, style) = if index == selected {
                ("› ", theme.user)
            } else {
                ("  ", theme.assistant)
            };
            lines.push(Line::from(Span::styled(format!("{prefix}{item}"), style)));
        }
    }
    if let Some(error) = error {
        lines.push(Line::from(Span::styled(error.to_owned(), theme.notice)));
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(format!(" {title} "))
                .borders(Borders::ALL)
                .border_style(theme.border),
        ),
        rect,
    );
}

/// Draw a centered single-line input prompt with optional masking and error.
#[allow(clippy::too_many_arguments)]
pub fn render_prompt(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    hint: &str,
    value: &str,
    masked: bool,
    error: Option<&str>,
    theme: &Theme,
) {
    let height = (5 + u16::from(error.is_some())).min(area.height);
    let rect = centered(area, 72, height);
    frame.render_widget(Clear, rect);

    let shown = if masked {
        "•".repeat(value.chars().count())
    } else {
        value.to_owned()
    };
    let mut lines = vec![
        Line::from(Span::styled(hint.to_owned(), theme.muted)),
        Line::from(Span::styled(format!("{shown}▏"), theme.user)),
    ];
    if let Some(error) = error {
        lines.push(Line::from(Span::styled(error.to_owned(), theme.notice)));
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .title(format!(" {title} "))
                .borders(Borders::ALL)
                .border_style(theme.border),
        ),
        rect,
    );
}

/// Draw the approval dialog, including an optional diff preview.
pub fn render_approval(
    frame: &mut Frame,
    area: Rect,
    tool: &str,
    summary: &str,
    diff: Option<&str>,
    scroll: &mut u16,
    theme: &Theme,
) {
    let mut body = Vec::new();
    let mut summary_lines = summary.lines();
    for line in summary_lines.by_ref().take(4) {
        body.push(Line::from(Span::styled(line.to_owned(), theme.notice)));
    }
    if summary_lines.next().is_some() {
        body.push(Line::from(Span::styled("…", theme.muted)));
    }

    match diff {
        Some(diff) if !diff.is_empty() => {
            body.push(Line::default());
            body.extend(diff_view::lines(diff, theme, MAX_DIFF_LINES));
        }
        _ => body.push(Line::from(Span::styled(
            "No diff preview is available for this change.",
            theme.muted,
        ))),
    }
    body.push(Line::from(Span::styled(
        "y allow · s allow for session · n deny",
        theme.muted,
    )));

    let paragraph = Paragraph::new(body).wrap(Wrap { trim: false });
    let width = centered(area, 86, 0).width.saturating_sub(2);
    let height = u16::try_from(paragraph.line_count(width).saturating_add(2)).unwrap_or(u16::MAX);
    let rect = centered(area, 86, height);
    let max_scroll = height.saturating_sub(rect.height);
    *scroll = (*scroll).min(max_scroll);
    let title = if max_scroll > 0 {
        format!(" Approval · {tool} · ↑↓ ")
    } else {
        format!(" Approval · {tool} ")
    };
    frame.render_widget(Clear, rect);
    frame.render_widget(
        paragraph
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(theme.notice),
            )
            .scroll((*scroll, 0)),
        rect,
    );
}

fn centered(area: Rect, width_percent: u16, height: u16) -> Rect {
    let width = (area.width * width_percent / 100).max(20).min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_navigation_clamps_and_confirms() {
        let mut dialog = DialogState::new(3, 0);
        assert_eq!(dialog.handle_key(KeyAction::Up), DialogAction::None);
        assert_eq!(dialog.selected(), 0);
        dialog.handle_key(KeyAction::Down);
        dialog.handle_key(KeyAction::Down);
        dialog.handle_key(KeyAction::Down);
        assert_eq!(dialog.selected(), 2);
        assert_eq!(dialog.handle_key(KeyAction::Newline), DialogAction::Select);
        assert_eq!(dialog.handle_key(KeyAction::Escape), DialogAction::Cancel);

        let mut empty = DialogState::new(0, 5);
        assert_eq!(empty.selected(), 0);
        assert_eq!(empty.handle_key(KeyAction::Newline), DialogAction::None);
    }

    #[test]
    fn renders_pickers_and_approval_without_panicking() {
        let theme = Theme::default();
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_list(
                    frame,
                    frame.area(),
                    "Models",
                    "Enter select · Esc cancel",
                    &["a".into(), "b".into()],
                    1,
                    &theme,
                );
                render_approval(
                    frame,
                    frame.area(),
                    "write",
                    "Replace one line",
                    Some("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n"),
                    &mut 0,
                    &theme,
                );
            })
            .unwrap();

        let wide = ratatui::backend::TestBackend::new(24, 6);
        let mut terminal = ratatui::Terminal::new(wide).unwrap();
        terminal
            .draw(|frame| {
                render_list(
                    frame,
                    frame.area(),
                    "Sessions",
                    "Enter resume",
                    &[],
                    0,
                    &theme,
                );
                render_approval(frame, frame.area(), "write", "", None, &mut 0, &theme);
            })
            .unwrap();
    }
}
