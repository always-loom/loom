//! File picker search state and result navigation.

use crate::keymap::KeyAction;

/// Satu baris picker: teks yang ditampilkan dan teks yang disisipkan.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PickerItem {
    pub label: String,
    pub detail: String,
    pub hint: String,
    pub insert: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePickerState {
    query: String,
    results: Vec<PickerItem>,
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

    pub fn results(&self) -> &[PickerItem] {
        &self.results
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn set_results(&mut self, results: Vec<PickerItem>) {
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
                .map(|item| PickerAction::Select(item.insert.clone()))
                .unwrap_or(PickerAction::Cancel),
            KeyAction::Escape => PickerAction::Cancel,
            _ => PickerAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, insert: &str) -> PickerItem {
        PickerItem {
            label: label.into(),
            detail: String::new(),
            hint: String::new(),
            insert: insert.into(),
        }
    }

    #[test]
    fn select_returns_insert_text() {
        let mut picker = FilePickerState::default();
        picker.set_results(vec![PickerItem {
            label: "read".into(),
            detail: "Read a file".into(),
            hint: "<path>".into(),
            insert: "/read ".into(),
        }]);
        assert_eq!(
            picker.handle_key(KeyAction::Submit),
            PickerAction::Select("/read ".into())
        );
    }

    #[test]
    fn query_updates_and_selection_stays_within_results() {
        let mut picker = FilePickerState::default();
        picker.set_results(vec![
            item("src/a.rs", "@src/a.rs "),
            item("src/b.rs", "@src/b.rs "),
        ]);

        assert_eq!(
            picker.handle_key(KeyAction::Insert('b')),
            PickerAction::Search("b".into())
        );
        picker.handle_key(KeyAction::Down);
        assert_eq!(picker.selected(), 1);
        assert_eq!(
            picker.handle_key(KeyAction::Submit),
            PickerAction::Select("@src/b.rs ".into())
        );
    }
}
