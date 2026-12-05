//! Saved-session picker dialog state.

use crate::{
    dialogs::{DialogAction, DialogState},
    keymap::KeyAction,
};
use loom_core::SessionSummary;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionPickerAction {
    None,
    Select(String),
    Cancel,
}

pub struct SessionPickerState {
    sessions: Vec<SessionSummary>,
    dialog: DialogState,
}

impl SessionPickerState {
    pub fn new(sessions: Vec<SessionSummary>) -> Self {
        Self {
            dialog: DialogState::new(sessions.len(), 0),
            sessions,
        }
    }

    pub fn labels(&self) -> Vec<String> {
        self.sessions.iter().map(label).collect()
    }

    pub fn selected(&self) -> usize {
        self.dialog.selected()
    }

    pub fn handle_key(&mut self, action: KeyAction) -> SessionPickerAction {
        match self.dialog.handle_key(action) {
            DialogAction::Select => self
                .sessions
                .get(self.dialog.selected())
                .map(|session| SessionPickerAction::Select(session.id.clone()))
                .unwrap_or(SessionPickerAction::None),
            DialogAction::Cancel => SessionPickerAction::Cancel,
            DialogAction::None => SessionPickerAction::None,
        }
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
}
