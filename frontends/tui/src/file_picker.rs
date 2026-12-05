//! Status pencarian dan navigasi hasil picker file.

use crate::keymap::KeyAction;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePickerState {
    query: String,
    results: Vec<String>,
    selected: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PickerAction {
    None,
    Search(String),
    Select(String),
    Cancel,
}

impl FilePickerState {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn results(&self) -> &[String] {
        &self.results
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn set_results(&mut self, results: Vec<String>) {
        self.results = results;
        self.selected = self.selected.min(self.results.len().saturating_sub(1));
    }

    pub fn handle_key(&mut self, action: KeyAction) -> PickerAction {
        match action {
            KeyAction::Insert(character) => {
                self.query.push(character);
                PickerAction::Search(self.query.clone())
            }
            KeyAction::Backspace => {
                if self.query.pop().is_some() {
                    PickerAction::Search(self.query.clone())
                } else {
                    PickerAction::None
                }
            }
            KeyAction::Up => {
                self.selected = self.selected.saturating_sub(1);
                PickerAction::None
            }
            KeyAction::Down => {
                if !self.results.is_empty() {
                    self.selected = (self.selected + 1).min(self.results.len() - 1);
                }
                PickerAction::None
            }
            KeyAction::PageUp => {
                self.selected = self.selected.saturating_sub(5);
                PickerAction::None
            }
            KeyAction::PageDown => {
                if !self.results.is_empty() {
                    self.selected = (self.selected + 5).min(self.results.len() - 1);
                }
                PickerAction::None
            }
            KeyAction::Newline | KeyAction::Submit => self
                .results
                .get(self.selected)
                .cloned()
                .map_or(PickerAction::Cancel, PickerAction::Select),
            KeyAction::Escape => PickerAction::Cancel,
            _ => PickerAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_updates_and_selection_stays_within_results() {
        let mut picker = FilePickerState::default();
        picker.set_results(vec!["src/a.rs".into(), "src/b.rs".into()]);

        assert_eq!(
            picker.handle_key(KeyAction::Insert('b')),
            PickerAction::Search("b".into())
        );
        picker.handle_key(KeyAction::Down);
        assert_eq!(picker.selected(), 1);
        assert_eq!(
            picker.handle_key(KeyAction::Submit),
            PickerAction::Select("src/b.rs".into())
        );
    }
}
