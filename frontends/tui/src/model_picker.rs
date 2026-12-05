//! Model picker dialog state.

use crate::{
    dialogs::{DialogAction, DialogState},
    keymap::KeyAction,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerAction {
    None,
    Select(String),
    Cancel,
}

pub struct ModelPickerState {
    models: Vec<String>,
    dialog: DialogState,
}

impl ModelPickerState {
    pub fn new(models: Vec<String>, current: &str) -> Self {
        let selected = models
            .iter()
            .position(|model| model == current)
            .unwrap_or(0);
        Self {
            dialog: DialogState::new(models.len(), selected),
            models,
        }
    }

    pub fn models(&self) -> &[String] {
        &self.models
    }

    pub fn selected(&self) -> usize {
        self.dialog.selected()
    }

    pub fn handle_key(&mut self, action: KeyAction) -> ModelPickerAction {
        match self.dialog.handle_key(action) {
            DialogAction::Select => self
                .models
                .get(self.dialog.selected())
                .cloned()
                .map(ModelPickerAction::Select)
                .unwrap_or(ModelPickerAction::None),
            DialogAction::Cancel => ModelPickerAction::Cancel,
            DialogAction::None => ModelPickerAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> ModelPickerState {
        ModelPickerState::new(vec!["alpha".into(), "beta".into(), "gamma".into()], "beta")
    }

    #[test]
    fn opens_on_the_active_model_and_selects_after_navigation() {
        let mut picker = picker();
        assert_eq!(picker.selected(), 1);
        assert_eq!(picker.handle_key(KeyAction::Down), ModelPickerAction::None);
        assert_eq!(
            picker.handle_key(KeyAction::Newline),
            ModelPickerAction::Select("gamma".into())
        );
        assert_eq!(
            picker.handle_key(KeyAction::Escape),
            ModelPickerAction::Cancel
        );
    }

    #[test]
    fn falls_back_to_the_first_model_and_ignores_unknown_keys() {
        let mut picker = ModelPickerState::new(vec!["alpha".into()], "missing");
        assert_eq!(picker.selected(), 0);
        assert_eq!(
            picker.handle_key(KeyAction::Insert('x')),
            ModelPickerAction::None
        );
    }
}
