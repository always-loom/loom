//! Saved-session picker dialog state.

use crate::{
    dialogs::{DialogAction, DialogState},
    keymap::KeyAction,
};
use nonius_core::SessionSummary;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionPickerAction {
    None,
    Select(String),
    Cancel,
}

pub struct SessionPickerState {
    sessions: Vec<SessionSummary>,
    query: String,
    filtered: Vec<usize>,
    dialog: DialogState,
}

impl SessionPickerState {
    pub fn new(sessions: Vec<SessionSummary>) -> Self {
        let filtered: Vec<usize> = (0..sessions.len()).collect();
        Self {
            dialog: DialogState::new(filtered.len(), 0),
            sessions,
            query: String::new(),
            filtered,
        }
    }

    pub fn labels(&self) -> Vec<String> {
        self.filtered
            .iter()
            .filter_map(|&index| self.sessions.get(index).map(label))
            .collect()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected(&self) -> usize {
        self.dialog.selected()
    }

    pub fn handle_key(&mut self, action: KeyAction) -> SessionPickerAction {
        match action {
            KeyAction::Insert(character) => {
                self.query.push(character);
                self.refilter();
                return SessionPickerAction::None;
            }
            KeyAction::Backspace => {
                if self.query.pop().is_some() {
                    self.refilter();
                }
                return SessionPickerAction::None;
            }
            _ => {}
        }
        match self.dialog.handle_key(action) {
            DialogAction::Select => self
                .filtered
                .get(self.dialog.selected())
                .and_then(|&index| self.sessions.get(index))
                .map(|session| SessionPickerAction::Select(session.id.clone()))
                .unwrap_or(SessionPickerAction::None),
            DialogAction::Cancel => SessionPickerAction::Cancel,
            DialogAction::None => SessionPickerAction::None,
        }
    }

    fn refilter(&mut self) {
        let needle = self.query.to_ascii_lowercase();
        self.filtered = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| {
                needle.is_empty() || label(session).to_ascii_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.dialog = DialogState::new(self.filtered.len(), 0);
    }
}

pub fn label(session: &SessionSummary) -> String {
    let model = session.model.as_deref().unwrap_or("default model");
    let short_id = session.id.get(..8).unwrap_or(&session.id);
    format!("{} · {model} · {short_id}", session.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, title: &str, model: Option<&str>, updated_at: i64) -> SessionSummary {
        SessionSummary {
            id: id.into(),
            title: title.into(),
            model: model.map(str::to_owned),
            updated_at,
        }
    }

    #[test]
    fn labels_sessions_with_title_model_and_short_id() {
        let summary = session("1234567890", "Refactor parser", Some("claude"), 10);
        assert_eq!(label(&summary), "Refactor parser · claude · 12345678");
        assert_eq!(
            label(&session("short", "Untitled", None, 0)),
            "Untitled · default model · short"
        );
    }

    #[test]
    fn selects_the_highlighted_session_and_cancels_on_escape() {
        let mut picker = SessionPickerState::new(vec![
            session("a", "First", Some("m1"), 2),
            session("b", "Second", Some("m2"), 1),
        ]);
        assert_eq!(picker.labels().len(), 2);
        assert_eq!(
            picker.handle_key(KeyAction::Down),
            SessionPickerAction::None
        );
        assert_eq!(
            picker.handle_key(KeyAction::Newline),
            SessionPickerAction::Select("b".into())
        );
        assert_eq!(
            picker.handle_key(KeyAction::Escape),
            SessionPickerAction::Cancel
        );
    }

    #[test]
    fn filters_sessions_by_substring() {
        let mut picker = SessionPickerState::new(vec![
            session("11111111-aaaa", "Fix login", Some("gpt-4o"), 2),
            session("22222222-bbbb", "Add tests", Some("claude"), 1),
        ]);
        for c in "tests".chars() {
            assert_eq!(
                picker.handle_key(KeyAction::Insert(c)),
                SessionPickerAction::None
            );
        }
        assert_eq!(picker.labels().len(), 1);
        assert_eq!(
            picker.handle_key(KeyAction::Newline),
            SessionPickerAction::Select("22222222-bbbb".into())
        );
    }
}
