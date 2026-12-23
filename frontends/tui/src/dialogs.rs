//! Shared navigation and rendering for modal list dialogs.

use crate::{diff_view, keymap::KeyAction, theme::Theme};
use ratatui::{
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};
use unicode_width::UnicodeWidthStr;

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
    let height = (visible as u16 + 5 + error_lines).min(area.height);
    let rect = centered(area, 72, height);
    frame.render_widget(Clear, rect);

    let divider = "─".repeat(rect.width.saturating_sub(4) as usize);
    let row_bg = if theme.title.fg.is_some() {
        Color::Rgb(34, 46, 62)
    } else {
        Color::Reset
    };
    let mut lines = vec![Line::from(Span::styled(divider.clone(), theme.muted))];
    if items.is_empty() {
        lines.push(Line::from(Span::styled("Nothing to show.", theme.muted)));
    } else {
        let start = selected.saturating_add(1).saturating_sub(MAX_VISIBLE_ITEMS);
        for (index, item) in items.iter().enumerate().skip(start).take(MAX_VISIBLE_ITEMS) {
            let (prefix, style) = if index == selected {
                ("› ", theme.border_focused.bg(row_bg))
            } else {
                ("  ", theme.assistant)
            };
            lines.push(Line::from(Span::styled(format!("{prefix}{item}"), style)));
        }
    }
    if let Some(error) = error {
        lines.push(Line::from(Span::styled(error.to_owned(), theme.notice)));
    }
    lines.push(Line::from(Span::styled(divider, theme.muted)));
    lines.push(Line::from(Span::styled(hint.to_owned(), theme.muted)));
    frame.render_widget(Paragraph::new(lines).block(modal_block(title, theme)), rect);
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
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(modal_block(title, theme)),
        rect,
    );
}

/// Draw the approval dialog, including an optional diff preview.
#[allow(clippy::too_many_arguments)]
pub fn render_approval(
    frame: &mut Frame,
    area: Rect,
    tool: &str,
    summary: &str,
    diff: Option<&str>,
    hunks: Option<&diff_view::HunkReview>,
    selected: usize,
    scroll: &mut u16,
    theme: &Theme,
) {
    let mut body = Vec::new();
    let modal_width = width_at(area, 72);
    let width = modal_width.saturating_sub(4) as usize;
    let mut summary_lines = summary.lines();
    for line in summary_lines.by_ref().take(4) {
        body.extend(
            wrap_text(line, width)
                .into_iter()
                .map(|line| Line::from(Span::styled(line, theme.assistant))),
        );
    }
    if summary_lines.next().is_some() {
        body.push(Line::from(Span::styled("…", theme.muted)));
    }

    let path_approval = matches!(
        tool,
        nonius_protocol::op::EXTERNAL_FILE_APPROVAL | crate::app::WORKSPACE_APPROVAL
    );
    let one_call_only = summary.contains("one-call approval");
    let active_review = hunks.filter(|review| review.active);
    let diff = diff.map(|diff| active_review.map_or(diff, |review| review.preview(diff)));
    if let Some(review) = active_review {
        body.push(Line::from(Span::styled(review.label(), theme.title)));
    }
    match diff {
        Some(diff) if !diff.is_empty() => {
            body.push(Line::default());
            let limit = if active_review.is_some() {
                usize::MAX
            } else {
                MAX_DIFF_LINES
            };
            body.extend(diff_view::lines(diff, theme, limit));
        }
        _ if !path_approval => body.push(Line::from(Span::styled(
            "No diff preview is available for this change.",
            theme.muted,
        ))),
        _ => {}
    }
    let content_height = u16::try_from(body.len()).unwrap_or(u16::MAX);
    let desired_height = content_height.saturating_add(6).max(8).min(area.height);
    let max_height = (area.height.saturating_mul(72) / 100)
        .max(8)
        .min(area.height);
    let rect = centered(area, 72, desired_height.min(max_height));
    frame.render_widget(Clear, rect);
    let block = modal_block(&format!("Approval · {tool}"), theme);
    let inner = block.inner(rect);
    let footer_height = inner.height.min(4);
    let body_height = inner.height.saturating_sub(footer_height);
    let body_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: body_height,
    };
    let footer_area = Rect {
        x: inner.x,
        y: inner.y.saturating_add(body_height),
        width: inner.width,
        height: footer_height,
    };
    let paragraph = Paragraph::new(body);
    let max_scroll = u16::try_from(
        paragraph
            .line_count(body_area.width)
            .saturating_sub(usize::from(body_area.height)),
    )
    .unwrap_or(u16::MAX);
    *scroll = (*scroll).min(max_scroll);
    frame.render_widget(block, rect);
    frame.render_widget(paragraph.scroll((*scroll, 0)), body_area);

    if active_review.is_some() {
        frame.render_widget(
            Paragraph::new(
                "↑↓ hunk · Space toggle · PgUp/PgDn scroll\nEnter apply selected · Esc back",
            ),
            footer_area,
        );
        return;
    }

    let repeat = if one_call_only {
        "Allow once"
    } else if path_approval {
        "Trust this path (don’t ask again)"
    } else {
        "Allow for session"
    };
    let options: Vec<&str> = if one_call_only {
        vec!["Allow once", "Deny"]
    } else {
        vec!["Allow once", repeat, "Deny"]
    };
    let selected = selected.min(options.len().saturating_sub(1));
    let mut footer = options
        .iter()
        .enumerate()
        .take(usize::from(footer_height))
        .map(|(index, option)| {
            let (marker, style) = if index == selected {
                ("› ", theme.user)
            } else {
                ("  ", theme.assistant)
            };
            Line::from(Span::styled(format!("{marker}{option}"), style))
        })
        .collect::<Vec<_>>();
    if footer_height > 3 {
        footer.push(Line::from(Span::styled(
            if hunks.is_some() {
                "↑↓ move · Enter select · h review hunks · Esc deny"
            } else {
                "↑↓ move · Enter select · y/s/n shortcut · Esc deny"
            },
            theme.muted,
        )));
    }
    frame.render_widget(Paragraph::new(footer), footer_area);
}

fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let separator = usize::from(!line.is_empty());
        if !line.is_empty() && line.width() + separator + word.width() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        if word.width() <= width {
            line.push_str(word);
        } else {
            for character in word.chars() {
                if line.width() >= width {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(character);
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn modal_block(title: &str, theme: &Theme) -> Block<'static> {
    Block::default()
        .style(Style::default().bg(Color::Reset))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(title.to_owned(), theme.title),
            Span::raw(" "),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .border_style(theme.border)
}

fn width_at(area: Rect, width_percent: u16) -> u16 {
    (area.width * width_percent / 100).max(20).min(area.width)
}

fn centered(area: Rect, width_percent: u16, height: u16) -> Rect {
    let width = width_at(area, width_percent);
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
                    None,
                    2,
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
                render_approval(
                    frame,
                    frame.area(),
                    "write",
                    "",
                    None,
                    None,
                    2,
                    &mut 0,
                    &theme,
                );
            })
            .unwrap();
    }
}
