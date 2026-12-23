//! Centered modal for reviewing pending subagent git worktrees.

#![cfg_attr(not(test), allow(dead_code))]

use crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap};
use ratatui::Frame;

use crate::theme::Theme;
use crate::ui::diff_view::{render_inline_diff, InlineDiffState};

/// Summary of a single pending subagent worktree ready for review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub id: String,
    pub label: String,
    pub branch: String,
    pub modified: usize,
    pub untracked: usize,
    pub diff: String,
}

/// Action returned by [`WorktreeModalState::handle_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeAction {
    None,
    Close,
    Apply(String),
    Discard(String),
}

/// Interactive state for the worktree review modal.
#[derive(Clone, Debug)]
pub struct WorktreeModalState {
    pub entries: Vec<WorktreeEntry>,
    pub selected: usize,
    pub confirm_discard: bool,
    pub preview_diff: bool,
    pub scroll: u16,
}

impl WorktreeModalState {
    pub fn new(entries: Vec<WorktreeEntry>) -> Self {
        Self {
            entries,
            selected: 0,
            confirm_discard: false,
            preview_diff: false,
            scroll: 0,
        }
    }

    pub fn selected_entry(&self) -> Option<&WorktreeEntry> {
        self.entries.get(self.selected)
    }

    pub fn handle_key(&mut self, code: KeyCode) -> WorktreeAction {
        if self.confirm_discard {
            match code {
                KeyCode::Char('d') | KeyCode::Char('y') => {
                    self.confirm_discard = false;
                    if let Some(entry) = self.selected_entry() {
                        return WorktreeAction::Discard(entry.id.clone());
                    }
                    return WorktreeAction::None;
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.confirm_discard = false;
                    return WorktreeAction::None;
                }
                _ => return WorktreeAction::None,
            }
        }

        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.selected > 0 {
                    self.selected -= 1;
                    self.confirm_discard = false;
                    self.scroll = 0;
                }
                WorktreeAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < self.entries.len() {
                    self.selected += 1;
                    self.confirm_discard = false;
                    self.scroll = 0;
                }
                WorktreeAction::None
            }
            KeyCode::Enter | KeyCode::Char('p') => {
                if !self.entries.is_empty() {
                    self.preview_diff = !self.preview_diff;
                    self.scroll = 0;
                }
                WorktreeAction::None
            }
            KeyCode::Char('a') => {
                if let Some(entry) = self.selected_entry() {
                    WorktreeAction::Apply(entry.id.clone())
                } else {
                    WorktreeAction::None
                }
            }
            KeyCode::Char('d') => {
                if !self.entries.is_empty() {
                    self.confirm_discard = true;
                }
                WorktreeAction::None
            }
            KeyCode::Esc => {
                if self.preview_diff {
                    self.preview_diff = false;
                    self.scroll = 0;
                    WorktreeAction::None
                } else {
                    WorktreeAction::Close
                }
            }
            _ => WorktreeAction::None,
        }
    }
}

fn centered_rect(area: Rect, width_pct: u16, height_pct: u16) -> Rect {
    let width = area.width.saturating_mul(width_pct) / 100;
    let height = area.height.saturating_mul(height_pct) / 100;
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width.max(1), height.max(1))
}

/// Render the centered worktree review modal.
pub fn render_worktree_modal(
    frame: &mut Frame,
    area: Rect,
    state: &WorktreeModalState,
    theme: &Theme,
) {
    let modal = centered_rect(area, 80, 75);
    frame.render_widget(Clear, modal);

    let title = format!(" Worktrees ({}) ", state.entries.len());
    let block = Block::default()
        .title(Span::styled(title, theme.heading))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .padding(Padding::horizontal(1));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let hint_area = chunks[1];

    if state.entries.is_empty() {
        let empty = Paragraph::new(Line::from(Span::styled(
            "No pending subagent worktrees.",
            theme.muted,
        )));
        frame.render_widget(empty, body);
    } else if state.preview_diff {
        let mut lines = Vec::new();
        if let Some(entry) = state.selected_entry() {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{} ", entry.label),
                    theme.heading.add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("({})", entry.branch), theme.muted),
            ]));
            lines.push(Line::from(""));
            if entry.diff.trim().is_empty() {
                lines.push(Line::from(Span::styled("No diff available.", theme.muted)));
            } else {
                let diff_state = InlineDiffState::parse(&entry.diff);
                lines.extend(render_inline_diff(&diff_state, theme));
            }
        }
        let preview = Paragraph::new(lines)
            .scroll((state.scroll, 0))
            .wrap(Wrap { trim: false });
        frame.render_widget(preview, body);
    } else {
        let mut lines = Vec::new();
        if state.confirm_discard {
            if let Some(entry) = state.selected_entry() {
                lines.push(Line::from(Span::styled(
                    format!(
                        "Discard worktree '{}'? Press d/y to confirm, n to cancel.",
                        entry.label
                    ),
                    theme.border_plan.add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(""));
            }
        }

        for (idx, entry) in state.entries.iter().enumerate() {
            let selected = idx == state.selected;
            let prefix = if selected { "▸ " } else { "  " };
            let name_style = if selected {
                theme.border_focused.add_modifier(Modifier::BOLD)
            } else {
                theme.assistant
            };
            let counts = format!(
                "  {} modified, {} untracked",
                entry.modified, entry.untracked
            );
            lines.push(Line::from(vec![
                Span::styled(prefix, name_style),
                Span::styled(entry.label.clone(), name_style),
                Span::styled(format!(" [{}]", entry.branch), theme.muted),
                Span::styled(counts, theme.muted),
            ]));
        }

        let list = Paragraph::new(lines)
            .scroll((state.scroll, 0))
            .wrap(Wrap { trim: false });
        frame.render_widget(list, body);
    }

    let hint = Paragraph::new(Line::from(Span::styled(
        "↑↓ select · Enter preview · a apply · d discard · Esc close",
        theme.muted,
    )));
    frame.render_widget(hint, hint_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn sample_entries() -> Vec<WorktreeEntry> {
        vec![
            WorktreeEntry {
                id: "wt-1".into(),
                label: "auth-refactor".into(),
                branch: "nonius/wt-1".into(),
                modified: 2,
                untracked: 1,
                diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n-old_line\n+new_line\n"
                    .into(),
            },
            WorktreeEntry {
                id: "wt-2".into(),
                label: "ui-polish".into(),
                branch: "nonius/wt-2".into(),
                modified: 1,
                untracked: 0,
                diff: String::new(),
            },
        ]
    }

    fn render_to_string(state: &WorktreeModalState, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme = Theme::default();
        terminal
            .draw(|f| render_worktree_modal(f, f.area(), state, &theme))
            .unwrap();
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
    fn list_view_shows_modified_and_untracked_counts() {
        let state = WorktreeModalState::new(sample_entries());
        let text = render_to_string(&state, 100, 24);
        assert!(text.contains("auth-refactor"));
        assert!(text.contains("2 modified, 1 untracked"));
        assert!(text.contains("ui-polish"));
        assert!(text.contains("1 modified, 0 untracked"));
        assert!(text.contains("↑↓ select · Enter preview · a apply · d discard · Esc close"));
    }

    #[test]
    fn diff_preview_toggle_renders_diff_lines() {
        let mut state = WorktreeModalState::new(sample_entries());
        assert_eq!(state.handle_key(KeyCode::Enter), WorktreeAction::None);
        assert!(state.preview_diff);

        let text = render_to_string(&state, 100, 24);
        assert!(text.contains("old_line"));
        assert!(text.contains("new_line"));

        // Esc closes preview first before closing modal.
        assert_eq!(state.handle_key(KeyCode::Esc), WorktreeAction::None);
        assert!(!state.preview_diff);
        assert_eq!(state.handle_key(KeyCode::Esc), WorktreeAction::Close);
    }

    #[test]
    fn action_transitions_apply_discard_and_cancel() {
        let mut state = WorktreeModalState::new(sample_entries());
        assert_eq!(
            state.handle_key(KeyCode::Char('a')),
            WorktreeAction::Apply("wt-1".into())
        );

        // Move down to wt-2, start discard, cancel with n.
        assert_eq!(state.handle_key(KeyCode::Down), WorktreeAction::None);
        assert_eq!(state.handle_key(KeyCode::Char('d')), WorktreeAction::None);
        assert!(state.confirm_discard);
        assert_eq!(state.handle_key(KeyCode::Char('n')), WorktreeAction::None);
        assert!(!state.confirm_discard);

        // Confirm discard with d -> y.
        assert_eq!(state.handle_key(KeyCode::Char('d')), WorktreeAction::None);
        assert_eq!(
            state.handle_key(KeyCode::Char('y')),
            WorktreeAction::Discard("wt-2".into())
        );
        assert!(!state.confirm_discard);

        // Confirm discard with d -> d.
        assert_eq!(state.handle_key(KeyCode::Char('d')), WorktreeAction::None);
        assert_eq!(
            state.handle_key(KeyCode::Char('d')),
            WorktreeAction::Discard("wt-2".into())
        );
    }

    #[test]
    fn empty_worktrees_state_renders_message() {
        let mut state = WorktreeModalState::new(Vec::new());
        let text = render_to_string(&state, 80, 20);
        assert!(text.contains("No pending subagent worktrees."));
        assert_eq!(state.handle_key(KeyCode::Char('a')), WorktreeAction::None);
        assert_eq!(state.handle_key(KeyCode::Esc), WorktreeAction::Close);
    }
}
