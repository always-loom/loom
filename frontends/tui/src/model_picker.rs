//! Model picker dialog state.

use crate::{
    dialogs::{DialogAction, DialogState},
    keymap::KeyAction,
};

pub const ADD_PROVIDER_ENTRY: &str = "Add provider…";
pub const ADD_MODEL_ENTRY: &str = "Add model…";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerAction {
    None,
    Select(String),
    Cancel,
}

pub struct ModelPickerState {
    models: Vec<nonius_core::ModelChoice>,
    query: String,
    filtered: Vec<usize>,
    dialog: DialogState,
}

impl ModelPickerState {
    pub fn new(models: Vec<nonius_core::ModelChoice>, current: &str) -> Self {
        let filtered: Vec<usize> = (0..models.len()).collect();
        let selected = models
            .iter()
            .position(|model| model.id == current)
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
            .map(|&index| label(&self.models[index]))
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
                .map(|model| ModelPickerAction::Select(model.id.clone()))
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
                model.id == ADD_MODEL_ENTRY
                    || model.id == ADD_PROVIDER_ENTRY
                    || matches_query(model, &needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.dialog = DialogState::new(self.filtered.len(), 0);
    }
}

fn matches_query(model: &nonius_core::ModelChoice, query: &str) -> bool {
    let id = format!(
        "{} {}",
        model.id,
        model.provider.as_deref().unwrap_or_default()
    )
    .to_ascii_lowercase();
    query.split_whitespace().all(|term| match term {
        ":image" => model.images,
        ":pdf" => model.pdf,
        ":tools" => model.tools,
        _ => term.strip_prefix(":ctx>=").map_or_else(
            || id.contains(term),
            |minimum| {
                minimum
                    .parse::<u32>()
                    .is_ok_and(|minimum| model.context_window >= minimum)
            },
        ),
    })
}

fn label(model: &nonius_core::ModelChoice) -> String {
    if model.id == ADD_MODEL_ENTRY || model.id == ADD_PROVIDER_ENTRY {
        return model.id.clone();
    }
    let provider = model.provider.as_deref().unwrap_or("unknown provider");
    if model.context_window == 0 {
        return format!("[{provider}] {}", model.id);
    }
    let capabilities = [
        (model.images, "image"),
        (model.pdf, "PDF"),
        (model.tools, "tools"),
    ]
    .into_iter()
    .filter_map(|(supported, label)| supported.then_some(label))
    .collect::<Vec<_>>();
    format!(
        "[{provider}] {} · {} context {}",
        model.id,
        model.context_window,
        capabilities.join(" ")
    )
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
    fn combines_capabilities_and_minimum_context() {
        let mut candidate = nonius_core::ModelChoice::from("beta");
        candidate.images = true;
        candidate.tools = true;
        candidate.context_window = 65_536;
        assert!(matches_query(&candidate, "bet :image :tools :ctx>=32768"));
        assert!(!matches_query(&candidate, ":pdf"));
        assert!(!matches_query(&candidate, ":ctx>=65537"));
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
            vec![
                "[unknown provider] claude-sonnet".to_owned(),
                ADD_MODEL_ENTRY.to_owned()
            ]
        );
        assert_eq!(
            picker.handle_key(KeyAction::Newline),
            ModelPickerAction::Select("claude-sonnet".into())
        );
    }

    #[test]
    fn shows_provider_category_and_filters_by_provider() {
        let mut first = nonius_core::ModelChoice::from("shared");
        first.provider = Some("alpha".into());
        first.context_window = 128_000;
        let mut second = nonius_core::ModelChoice::from("beta::shared");
        second.provider = Some("beta".into());
        second.context_window = 128_000;
        let mut picker =
            ModelPickerState::new(vec![first, second, ADD_PROVIDER_ENTRY.into()], "shared");
        for c in "beta".chars() {
            picker.handle_key(KeyAction::Insert(c));
        }
        let visible = picker.visible_models();
        assert!(visible[0].starts_with("[beta] beta::shared"));
        assert_eq!(visible[1], ADD_PROVIDER_ENTRY);
    }
}
