//! Reusable rounded modal picker for finite slash-command choices (`/mode`, `/theme`, `/export`).

use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceKind {
    Mode,
    Theme,
    Export,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceItem {
    pub value: String,
    pub label: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceAction {
    None,
    Cancel,
    Select(ChoiceKind, String),
}

#[derive(Clone, Debug)]
pub struct ChoicePickerState {
    pub kind: ChoiceKind,
    pub title: String,
    pub items: Vec<ChoiceItem>,
    pub selected: usize,
}

impl ChoicePickerState {
    pub fn new(kind: ChoiceKind, title: impl Into<String>, items: Vec<ChoiceItem>) -> Self {
        Self {
            kind,
            title: title.into(),
            items,
            selected: 0,
        }
    }

    pub fn mode_picker(current: &str) -> Self {
        let items = vec![
            ChoiceItem {
                value: "build".into(),
                label: "Build".into(),
                detail: "Edit files and run tools directly".into(),
            },
            ChoiceItem {
                value: "plan".into(),
                label: "Plan".into(),
                detail: "Discuss first; approve before editing".into(),
            },
            ChoiceItem {
                value: "plan-only".into(),
                label: "Plan-only".into(),
                detail: "Read-only planning without build handoff".into(),
            },
        ];
        let mut state = Self::new(ChoiceKind::Mode, "Mode", items);
        if let Some(idx) = state
            .items
            .iter()
            .position(|item| item.value.eq_ignore_ascii_case(current))
        {
            state.selected = idx;
        }
        state
    }

    pub fn theme_picker() -> Self {
        let items = vec![
            ChoiceItem {
                value: "dark".into(),
                label: "dark".into(),
                detail: "Default dark palette".into(),
            },
            ChoiceItem {
                value: "light".into(),
                label: "light".into(),
                detail: "High-contrast light palette".into(),
            },
            ChoiceItem {
                value: "catppuccin".into(),
                label: "catppuccin".into(),
                detail: "Soft pastel mocha palette".into(),
            },
            ChoiceItem {
                value: "gruvbox".into(),
                label: "gruvbox".into(),
                detail: "Warm retro dark palette".into(),
            },
            ChoiceItem {
                value: "tokyo-night".into(),
                label: "tokyo-night".into(),
                detail: "Cool indigo night palette".into(),
            },
        ];
        Self::new(ChoiceKind::Theme, "Theme", items)
    }

    pub fn export_picker() -> Self {
        let items = vec![
            ChoiceItem {
                value: "md".into(),
                label: "Markdown (.md)".into(),
                detail: "Human-readable transcript with secret redaction".into(),
            },
            ChoiceItem {
                value: "json".into(),
                label: "JSON (.json)".into(),
                detail: "Structured export with secret redaction".into(),
            },
        ];
        Self::new(ChoiceKind::Export, "Export format", items)
    }

    pub fn handle_key(&mut self, code: KeyCode) -> ChoiceAction {
        match code {
            KeyCode::Esc => ChoiceAction::Cancel,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                ChoiceAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.items.is_empty() {
                    self.selected = (self.selected + 1).min(self.items.len() - 1);
                }
                ChoiceAction::None
            }
            KeyCode::Enter => self
                .items
                .get(self.selected)
                .map(|item| ChoiceAction::Select(self.kind, item.value.clone()))
                .unwrap_or(ChoiceAction::Cancel),
            _ => ChoiceAction::None,
        }
    }
}

pub fn render_choice_picker(
    frame: &mut Frame,
    area: Rect,
    state: &ChoicePickerState,
    theme: &Theme,
) {
    let width = area.width.clamp(24, 62).min(area.width);
    let height = (state.items.len() as u16 + 4).clamp(6, 14).min(area.height);
    let modal = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, modal);
    let block = Block::default()
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(state.title.clone(), theme.title),
            Span::raw(" "),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .padding(Padding::horizontal(1));

    let mut lines = Vec::new();
    let row_bg = if theme.title.fg.is_some() {
        ratatui::style::Color::Rgb(34, 46, 62)
    } else {
        ratatui::style::Color::Reset
    };
    lines.push(Line::from(Span::styled(
        "─".repeat(width.saturating_sub(4) as usize),
        theme.muted,
    )));
    for (idx, item) in state.items.iter().enumerate() {
        let active = idx == state.selected;
        let prefix = if active { "› " } else { "  " };
        let style = if active {
            theme
                .border_focused
                .bg(row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.assistant
        };
        let detail_style = if active {
            theme.muted.bg(row_bg)
        } else {
            theme.muted
        };
        lines.push(Line::from(vec![
            Span::styled(prefix, style),
            Span::styled(item.label.clone(), style),
            Span::styled(format!("  {}", item.detail), detail_style),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "─".repeat(width.saturating_sub(4) as usize),
        theme.muted,
    )));
    lines.push(Line::from(Span::styled(
        "↑↓ select · Enter apply · Esc cancel",
        theme.muted,
    )));

    frame.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: false }),
        modal,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn mode_picker_navigates_selects_and_cancels() {
        let mut picker = ChoicePickerState::mode_picker("build");
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.handle_key(KeyCode::Down), ChoiceAction::None);
        assert_eq!(
            picker.handle_key(KeyCode::Enter),
            ChoiceAction::Select(ChoiceKind::Mode, "plan".into())
        );
        assert_eq!(picker.handle_key(KeyCode::Esc), ChoiceAction::Cancel);
    }

    #[test]
    fn theme_and_export_pickers_render_cleanly() {
        let theme = Theme::default();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        let tp = ChoicePickerState::theme_picker();
        terminal
            .draw(|f| render_choice_picker(f, f.area(), &tp, &theme))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("gruvbox"));
        assert!(text.contains("tokyo-night"));

        let ep = ChoicePickerState::export_picker();
        terminal
            .draw(|f| render_choice_picker(f, f.area(), &ep, &theme))
            .unwrap();
        let text2: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text2.contains("Markdown"));
        assert!(text2.contains("JSON"));
    }
}
