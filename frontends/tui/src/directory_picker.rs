//! Directory list navigation. Core loads metadata for the selected directory.

use crate::{
    dialogs::{DialogAction, DialogState},
    keymap::KeyAction,
};
use nonius_core::DirectoryListing;
use std::path::PathBuf;

pub enum DirectoryAction {
    None,
    Browse(PathBuf),
    Select(PathBuf),
    Cancel,
}

pub struct DirectoryPicker {
    listing: DirectoryListing,
    pub workspace: bool,
    query: String,
    visible: Vec<usize>,
    dialog: DialogState,
}

impl DirectoryPicker {
    pub fn new(listing: DirectoryListing, workspace: bool) -> Self {
        let count = listing.children.len() + 1;
        Self {
            listing,
            workspace,
            query: String::new(),
            visible: (0..count).collect(),
            dialog: DialogState::new(count, 1),
        }
    }

    pub fn title(&self) -> String {
        format!("Directory · {}", self.listing.directory.display())
    }

    pub fn hint(&self) -> String {
        let controls = "↑↓ select · ← parent · → browse · Enter choose · Esc close";
        if self.query.is_empty() {
            controls.into()
        } else {
            format!("Filter: {} · {controls}", self.query)
        }
    }

    pub fn labels(&self) -> Vec<String> {
        self.visible
            .iter()
            .map(|index| self.label(*index))
            .collect()
    }

    pub fn selected(&self) -> usize {
        self.dialog.selected()
    }

    pub fn handle_key(&mut self, action: KeyAction) -> DirectoryAction {
        match action {
            KeyAction::Left => {
                return self
                    .listing
                    .parent
                    .clone()
                    .map_or(DirectoryAction::None, DirectoryAction::Browse);
            }
            KeyAction::Right => {
                return self
                    .visible
                    .get(self.selected())
                    .and_then(|index| index.checked_sub(1))
                    .map_or(DirectoryAction::None, |index| {
                        DirectoryAction::Browse(self.listing.children[index].clone())
                    });
            }
            KeyAction::Insert(character) => self.query.push(character),
            KeyAction::Backspace => {
                self.query.pop();
            }
            _ => {
                return match self.dialog.handle_key(action) {
                    DialogAction::Select => {
                        self.visible
                            .get(self.selected())
                            .map_or(DirectoryAction::None, |index| {
                                let path = match index.checked_sub(1) {
                                    Some(child) => &self.listing.children[child],
                                    None => &self.listing.directory,
                                };
                                DirectoryAction::Select(path.clone())
                            })
                    }
                    DialogAction::Cancel => DirectoryAction::Cancel,
                    DialogAction::None => DirectoryAction::None,
                }
            }
        }
        let query = self.query.to_lowercase();
        self.visible = (0..=self.listing.children.len())
            .filter(|index| query.is_empty() || self.label(*index).to_lowercase().contains(&query))
            .collect();
        self.dialog = DialogState::new(self.visible.len(), 0);
        DirectoryAction::None
    }

    fn label(&self, index: usize) -> String {
        match index.checked_sub(1) {
            Some(child) => self.listing.children[child]
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            None => "Use this directory".into(),
        }
    }
}
