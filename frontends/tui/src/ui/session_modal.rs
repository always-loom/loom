//! Modal session switcher supporting resume, rename, delete confirmation, and fork.

#![cfg_attr(not(test), allow(dead_code))]

use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: String,
    pub title: String,
    pub timestamp: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionModalAction {
    None,
    Close,
    Resume(String),
    Rename(String, String),
    Delete(String),
    Fork(String),
}

#[derive(Clone, Debug)]
pub struct SessionModalState {
    pub entries: Vec<SessionEntry>,
    pub selected: usize,
    pub confirm_delete: bool,
    pub renaming: Option<String>,
}

impl SessionModalState {
    pub fn new(entries: Vec<SessionEntry>) -> Self {
        Self {
            entries,
            selected: 0,
            confirm_delete: false,
            renaming: None,
        }
    }

    pub fn selected_entry(&self) -> Option<&SessionEntry> {
        self.entries.get(self.selected)
    }

    pub fn handle_key(&mut self, code: KeyCode) -> SessionModalAction {
        if let Some(buffer) = self.renaming.as_mut() {
            match code {
                KeyCode::Esc => {
                    self.renaming = None;
                    return SessionModalAction::None;
                }
                KeyCode::Enter => {
                    let new_title = buffer.trim().to_owned();
                    self.renaming = None;
                    if !new_title.is_empty() {
                        if let Some(entry) = self.selected_entry() {
                            return SessionModalAction::Rename(entry.id.clone(), new_title);
                        }
                    }
                    return SessionModalAction::None;
                }
                KeyCode::Backspace => {
                    buffer.pop();
                    return SessionModalAction::None;
                }
                KeyCode::Char(ch) => {
                    buffer.push(ch);
                    return SessionModalAction::None;
                }
                _ => return SessionModalAction::None,
            }
        }

        if self.confirm_delete {
            return match code {
                KeyCode::Char('y') | KeyCode::Char('d') => {
                    self.confirm_delete = false;
                    self.selected_entry()
                        .map(|entry| SessionModalAction::Delete(entry.id.clone()))
                        .unwrap_or(SessionModalAction::None)
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.confirm_delete = false;
                    SessionModalAction::None
                }
                _ => SessionModalAction::None,
            };
        }

        match code {
            KeyCode::Esc => SessionModalAction::Close,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                SessionModalAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.entries.is_empty() {
                    self.selected = (self.selected + 1).min(self.entries.len() - 1);
                }
                SessionModalAction::None
            }
            KeyCode::Enter => self
                .selected_entry()
                .map(|entry| SessionModalAction::Resume(entry.id.clone()))
                .unwrap_or(SessionModalAction::None),
            KeyCode::Char('r') => {
                if let Some(entry) = self.selected_entry() {
                    self.renaming = Some(entry.title.clone());
                }
                SessionModalAction::None
            }
            KeyCode::Char('d') => {
                if self.selected_entry().is_some() {
                    self.confirm_delete = true;
                }
                SessionModalAction::None
            }
            KeyCode::Char('f') => self
                .selected_entry()
                .map(|entry| SessionModalAction::Fork(entry.id.clone()))
                .unwrap_or(SessionModalAction::None),
            _ => SessionModalAction::None,
        }
    }
}

pub fn render_session_modal(
    frame: &mut Frame,
    area: Rect,
    state: &SessionModalState,
    theme: &Theme,
) {
    let width = area.width.clamp(20, 76).min(area.width);
    let height = area.height.clamp(8, 18).min(area.height);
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
            Span::styled("Sessions", theme.title),
            Span::raw(" "),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .padding(Padding::horizontal(1));

    let mut lines = Vec::new();
    let divider = "─".repeat(width.saturating_sub(4) as usize);
    lines.push(Line::from(Span::styled(divider.clone(), theme.muted)));
    let row_bg = if theme.title.fg.is_some() {
        ratatui::style::Color::Rgb(34, 46, 62)
    } else {
        ratatui::style::Color::Reset
    };
    if state.entries.is_empty() {
        lines.push(Line::from(Span::styled("No saved sessions.", theme.muted)));
    } else {
        for (idx, entry) in state.entries.iter().enumerate() {
            let selected = idx == state.selected;
            let prefix = if selected { "› " } else { "  " };
            let title_style = if selected {
                theme.border_focused.bg(row_bg).add_modifier(Modifier::BOLD)
            } else {
                theme.assistant
            };
            let ts_style = if selected {
                theme.muted.bg(row_bg)
            } else {
                theme.muted
            };
            lines.push(Line::from(vec![
                Span::styled(prefix, title_style),
                Span::styled(entry.title.clone(), title_style),
                Span::styled(format!("  {}", entry.timestamp), ts_style),
            ]));
            if !entry.summary.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("    {}", entry.summary),
                    theme.muted,
                )));
            }
        }
    }

    lines.push(Line::from(Span::styled(divider, theme.muted)));
    if let Some(buffer) = &state.renaming {
        lines.push(Line::from(vec![
            Span::styled("Rename: ", theme.border_plan.add_modifier(Modifier::BOLD)),
            Span::styled(format!("{buffer}▌"), theme.assistant),
            Span::styled("  Enter save · Esc cancel", theme.muted),
        ]));
    } else if state.confirm_delete {
        lines.push(Line::from(Span::styled(
            "Delete session? y/d confirm · n/Esc cancel",
            theme.error.add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "↑↓ select · Enter resume · r rename · d delete · f fork · Esc close",
            theme.muted,
        )));
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        modal,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn sample_entries() -> Vec<SessionEntry> {
        vec![
            SessionEntry {
                id: "s1".into(),
                title: "Auth refactor".into(),
                timestamp: "2026-12-20 10:00".into(),
                summary: "Updated JWT guard".into(),
            },
            SessionEntry {
                id: "s2".into(),
                title: "TUI polish".into(),
                timestamp: "2026-12-20 12:30".into(),
                summary: "Added themes".into(),
            },
        ]
    }

    #[test]
    fn resume_fork_rename_and_delete_confirm_actions() {
        let mut state = SessionModalState::new(sample_entries());
        assert_eq!(
            state.handle_key(KeyCode::Enter),
            SessionModalAction::Resume("s1".into())
        );
        assert_eq!(state.handle_key(KeyCode::Down), SessionModalAction::None);
        assert_eq!(
            state.handle_key(KeyCode::Char('f')),
            SessionModalAction::Fork("s2".into())
        );

        // Rename flow
        assert_eq!(
            state.handle_key(KeyCode::Char('r')),
            SessionModalAction::None
        );
        assert!(state.renaming.is_some());
        state.renaming = Some("New title".into());
        assert_eq!(
            state.handle_key(KeyCode::Enter),
            SessionModalAction::Rename("s2".into(), "New title".into())
        );

        // Delete confirm flow
        assert_eq!(
            state.handle_key(KeyCode::Char('d')),
            SessionModalAction::None
        );
        assert!(state.confirm_delete);
        assert_eq!(
            state.handle_key(KeyCode::Char('n')),
            SessionModalAction::None
        );
        assert!(!state.confirm_delete);
        assert_eq!(
            state.handle_key(KeyCode::Char('d')),
            SessionModalAction::None
        );
        assert_eq!(
            state.handle_key(KeyCode::Char('y')),
            SessionModalAction::Delete("s2".into())
        );
        assert_eq!(state.handle_key(KeyCode::Esc), SessionModalAction::Close);
    }

    #[test]
    fn renders_sessions_and_empty_state() {
        let theme = Theme::default();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        let state = SessionModalState::new(sample_entries());
        terminal
            .draw(|frame| render_session_modal(frame, frame.area(), &state, &theme))
            .unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(rendered.contains("Auth refactor"));
        assert!(rendered.contains("TUI polish"));

        let empty = SessionModalState::new(Vec::new());
        terminal
            .draw(|frame| render_session_modal(frame, frame.area(), &empty, &theme))
            .unwrap();
        let empty_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(empty_text.contains("No saved sessions."));
    }
}
