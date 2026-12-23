//! Centered modal command palette (`Ctrl+K` / `Ctrl+P`).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use ratatui::Frame;

use crate::theme::Theme;

/// Category of an entry shown in the command palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteKind {
    Command,
    Session,
    Action,
}

impl PaletteKind {
    fn badge(&self) -> &'static str {
        match self {
            Self::Command => "cmd",
            Self::Session => "ses",
            Self::Action => "act",
        }
    }
}

/// A single selectable item in the command palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    pub kind: PaletteKind,
    pub label: String,
    pub detail: String,
    pub payload: String,
}

/// State for the command palette modal.
#[derive(Clone, Debug)]
pub struct CommandPaletteState {
    pub query: String,
    pub items: Vec<PaletteItem>,
    pub selected: usize,
}

/// Case-insensitive subsequence fuzzy scorer.
///
/// Returns `Some(0)` for an empty query, `None` when `query` is not a
/// subsequence of `text`, and higher scores for prefix and consecutive matches.
pub fn fuzzy_score(query: &str, text: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }

    let q_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let t_chars: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();

    let mut q_idx = 0usize;
    let mut score = 0usize;
    let mut prev_match: Option<usize> = None;

    for (t_idx, ch) in t_chars.iter().enumerate() {
        if *ch == q_chars[q_idx] {
            score += 10;
            if t_idx == 0 {
                score += 15;
            }
            if let Some(prev) = prev_match {
                if t_idx == prev + 1 {
                    score += 12;
                }
            }
            prev_match = Some(t_idx);
            q_idx += 1;
            if q_idx == q_chars.len() {
                // Slight bonus for shorter/exact targets.
                if q_chars.len() == t_chars.len() {
                    score += 20;
                }
                return Some(score);
            }
        }
    }

    None
}

impl CommandPaletteState {
    pub fn new(items: Vec<PaletteItem>) -> Self {
        Self {
            query: String::new(),
            items,
            selected: 0,
        }
    }

    /// Items matching `self.query`, sorted by descending score while preserving
    /// original order on ties.
    pub fn filtered(&self) -> Vec<&PaletteItem> {
        let query = self.query.trim();
        let mut scored: Vec<(usize, &PaletteItem)> = self
            .items
            .iter()
            .filter_map(|item| {
                let label_score = fuzzy_score(query, &item.label);
                let detail_score = fuzzy_score(query, &item.detail);
                let best = match (label_score, detail_score) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                best.map(|score| (score, item))
            })
            .collect();

        // Stable sort descending by score preserves original order on ties.
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        scored.into_iter().map(|(_, item)| item).collect()
    }

    pub fn insert_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.clamp_selection();
    }

    pub fn move_up(&mut self) {
        let count = self.filtered().len();
        if count == 0 {
            self.selected = 0;
        } else {
            self.selected = self.selected.saturating_sub(1).min(count - 1);
        }
    }

    pub fn move_down(&mut self) {
        let count = self.filtered().len();
        if count == 0 {
            self.selected = 0;
        } else {
            self.selected = (self.selected + 1).min(count - 1);
        }
    }

    pub fn selected_item(&self) -> Option<&PaletteItem> {
        let items = self.filtered();
        if items.is_empty() {
            return None;
        }
        items.get(self.selected.min(items.len() - 1)).copied()
    }

    fn clamp_selection(&mut self) {
        let count = self.filtered().len();
        if count == 0 {
            self.selected = 0;
        } else if self.selected >= count {
            self.selected = count - 1;
        }
    }
}

/// Build the default palette entries from slash commands, recent sessions, and
/// built-in quick actions.
pub fn default_items(commands: &[(&str, &str)], sessions: &[(String, String)]) -> Vec<PaletteItem> {
    let mut items = Vec::with_capacity(commands.len() + sessions.len() + 3);

    for (name, description) in commands {
        let label = if name.starts_with('/') {
            (*name).to_string()
        } else {
            format!("/{name}")
        };
        items.push(PaletteItem {
            kind: PaletteKind::Command,
            payload: label.clone(),
            label,
            detail: (*description).to_string(),
        });
    }

    for (id, title) in sessions {
        items.push(PaletteItem {
            kind: PaletteKind::Session,
            label: title.clone(),
            detail: id.clone(),
            payload: id.clone(),
        });
    }

    for (label, detail, payload) in [
        (
            "Cycle Mode",
            "Switch between build and plan mode",
            "cycle_mode",
        ),
        (
            "Toggle Search",
            "Search conversation history",
            "toggle_search",
        ),
        (
            "Clear Conversation",
            "Start a fresh empty view",
            "clear_conversation",
        ),
    ] {
        items.push(PaletteItem {
            kind: PaletteKind::Action,
            label: label.to_string(),
            detail: detail.to_string(),
            payload: payload.to_string(),
        });
    }

    items
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

/// Render the centered rounded command palette modal.
pub fn render_palette(frame: &mut Frame, area: Rect, state: &CommandPaletteState, theme: &Theme) {
    if area.width < 12 || area.height < 6 {
        return;
    }

    let modal_width = area.width.saturating_sub(4).clamp(20, 72);
    let modal_height = area.height.saturating_sub(2).clamp(6, 16);
    let modal_area = centered_rect(area, modal_width, modal_height);

    frame.render_widget(Clear, modal_area);

    let block = Block::default()
        .title(Span::styled(" Command Palette ", theme.title))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .padding(Padding::horizontal(1));
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    let [input_area, list_area, hint_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let input_line = Line::from(vec![
        Span::styled("› ", theme.cursor),
        Span::styled(state.query.as_str(), theme.assistant),
        Span::styled("▌", theme.cursor),
    ]);
    frame.render_widget(Paragraph::new(input_line), input_area);

    let filtered = state.filtered();
    let max_rows = list_area.height as usize;
    let selected = if filtered.is_empty() {
        0
    } else {
        state.selected.min(filtered.len() - 1)
    };
    let scroll_offset = if max_rows > 0 && selected >= max_rows {
        selected + 1 - max_rows
    } else {
        0
    };

    let rows: Vec<Line> = if filtered.is_empty() {
        vec![Line::from(Span::styled("No matching items", theme.muted))]
    } else {
        filtered
            .iter()
            .enumerate()
            .skip(scroll_offset)
            .take(max_rows)
            .map(|(idx, item)| {
                let is_selected = idx == selected;
                let badge_style = match item.kind {
                    PaletteKind::Command => theme.badge_mode_build,
                    PaletteKind::Session => theme.badge_trusted,
                    PaletteKind::Action => theme.badge_mode_plan,
                };
                let label_style = if is_selected {
                    theme.title.add_modifier(Modifier::REVERSED)
                } else {
                    theme.assistant
                };
                let detail_style = if is_selected {
                    theme.notice.add_modifier(Modifier::REVERSED)
                } else {
                    theme.muted
                };

                let mut spans = vec![
                    Span::styled(if is_selected { "▸ " } else { "  " }, theme.cursor),
                    Span::styled(format!("[{}] ", item.kind.badge()), badge_style),
                    Span::styled(item.label.as_str(), label_style),
                ];
                if !item.detail.is_empty() {
                    spans.push(Span::styled("  ", detail_style));
                    spans.push(Span::styled(item.detail.as_str(), detail_style));
                }
                Line::from(spans)
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(rows), list_area);

    let hint_line = Line::from(Span::styled(
        "↑↓ select · Enter run · Esc close",
        theme.muted,
    ));
    frame.render_widget(Paragraph::new(hint_line), hint_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn buffer_text(backend: &TestBackend) -> String {
        let buf = backend.buffer();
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
    fn fuzzy_score_matches_exact_subsequence_and_case_insensitive() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
        assert_eq!(fuzzy_score("xyz", "hello"), None);

        let exact = fuzzy_score("help", "help").unwrap();
        let prefix = fuzzy_score("he", "help").unwrap();
        let subseq = fuzzy_score("hp", "help").unwrap();
        let upper = fuzzy_score("HELP", "help").unwrap();

        assert!(exact > prefix);
        assert!(prefix > subseq);
        assert_eq!(exact, upper);
    }

    #[test]
    fn filtered_orders_by_score_and_preserves_ties() {
        let items = vec![
            PaletteItem {
                kind: PaletteKind::Command,
                label: "/alpha".into(),
                detail: "first".into(),
                payload: "/alpha".into(),
            },
            PaletteItem {
                kind: PaletteKind::Command,
                label: "/beta".into(),
                detail: "second".into(),
                payload: "/beta".into(),
            },
            PaletteItem {
                kind: PaletteKind::Action,
                label: "Cycle Mode".into(),
                detail: "Switch mode".into(),
                payload: "cycle_mode".into(),
            },
        ];

        let mut state = CommandPaletteState::new(items);
        let all = state.filtered();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].label, "/alpha");
        assert_eq!(all[1].label, "/beta");
        assert_eq!(all[2].label, "Cycle Mode");

        state.query = "cycle".into();
        let matched = state.filtered();
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].label, "Cycle Mode");
    }

    #[test]
    fn selection_clamps_and_returns_selected_item() {
        let items = default_items(
            &[("help", "Show help"), ("clear", "Clear screen")],
            &[("s-1".into(), "Recent session".into())],
        );
        let mut state = CommandPaletteState::new(items);

        assert_eq!(
            state.selected_item().map(|i| i.label.as_str()),
            Some("/help")
        );
        state.move_up();
        assert_eq!(state.selected, 0);

        for _ in 0..20 {
            state.move_down();
        }
        assert_eq!(state.selected, state.filtered().len() - 1);
        assert!(state.selected_item().is_some());

        state.insert_char('z');
        state.insert_char('z');
        state.insert_char('z');
        assert_eq!(state.selected_item(), None);
        assert_eq!(state.selected, 0);

        state.backspace();
        state.backspace();
        state.backspace();
        assert_eq!(
            state.selected_item().map(|i| i.label.as_str()),
            Some("/help")
        );
    }

    #[test]
    fn render_palette_80x24_and_60x14() {
        let items = default_items(
            &[("help", "Show help"), ("model", "Switch model")],
            &[("ses-1".into(), "Debug build".into())],
        );
        let mut state = CommandPaletteState::new(items);
        state.query = "he".into();
        let theme = Theme::default();

        for (w, h) in [(80, 24), (60, 14)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| {
                    render_palette(frame, frame.area(), &state, &theme);
                })
                .unwrap();

            let text = buffer_text(terminal.backend());
            assert!(text.contains("› he▌"), "missing query prompt at {w}x{h}");
            assert!(text.contains("/help"), "missing filtered item at {w}x{h}");
            assert!(
                text.contains("↑↓ select · Enter run · Esc close"),
                "missing hint line at {w}x{h}"
            );
        }
    }
}
