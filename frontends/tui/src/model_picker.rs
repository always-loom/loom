//! Model picker dialog state.

use crate::{
    dialogs::{DialogAction, DialogState},
    keymap::KeyAction,
};

pub const ADD_MODEL_ENTRY: &str = "Add model…";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerAction {
    None,
    Select(String),
    Cancel,
}

pub struct ModelPickerState {
    models: Vec<String>,
    query: String,
    filtered: Vec<usize>,
    dialog: DialogState,
}

impl ModelPickerState {
    pub fn new(models: Vec<String>, current: &str) -> Self {
        let filtered: Vec<usize> = (0..models.len()).collect();
        let selected = models
            .iter()
            .position(|model| model == current)
            .unwrap_or(0);
        Self {
            dialog: DialogState::new(filtered.len(), selected),
            models,
            query: String::new(),
            filtered,
        }
    }

    pub fn visible_models(&self) -> Vec<String> {
        self.filtered
            .iter()
            .filter_map(|&index| self.models.get(index).cloned())
            .collect()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected(&self) -> usize {
        self.dialog.selected()
    }

    pub fn handle_key(&mut self, action: KeyAction) -> ModelPickerAction {
        match action {
            KeyAction::Insert(character) => {
                self.query.push(character);
                self.refilter();
                return ModelPickerAction::None;
            }
            KeyAction::Backspace => {
                if self.query.pop().is_some() {
                    self.refilter();
                }
                return ModelPickerAction::None;
            }
            _ => {}
        }
        match self.dialog.handle_key(action) {
            DialogAction::Select => self
                .filtered
                .get(self.dialog.selected())
                .and_then(|&index| self.models.get(index))
                .cloned()
                .map(ModelPickerAction::Select)
                .unwrap_or(ModelPickerAction::None),
            DialogAction::Cancel => ModelPickerAction::Cancel,
            DialogAction::None => ModelPickerAction::None,
        }
    }

    fn refilter(&mut self) {
        let needle = self.query.to_ascii_lowercase();
        self.filtered = self
            .models
            .iter()
            .enumerate()
            .filter(|(_, model)| {
                model.as_str() == ADD_MODEL_ENTRY
                    || needle.is_empty()
                    || model.to_ascii_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.dialog = DialogState::new(self.filtered.len(), 0);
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

    #[test]
    fn filters_models_by_substring_and_keeps_add_model_entry() {
        let mut picker = ModelPickerState::new(
            vec![
                "gpt-4o".into(),
                "claude-sonnet".into(),
                ADD_MODEL_ENTRY.into(),
            ],
            "gpt-4o",
        );
        for c in "son".chars() {
            assert_eq!(
                picker.handle_key(KeyAction::Insert(c)),
                ModelPickerAction::None
            );
        }
        assert_eq!(
            picker.visible_models(),
            vec!["claude-sonnet".to_owned(), ADD_MODEL_ENTRY.to_owned()]
        );
        assert_eq!(
            picker.handle_key(KeyAction::Newline),
            ModelPickerAction::Select("claude-sonnet".into())
        );
    }
}
