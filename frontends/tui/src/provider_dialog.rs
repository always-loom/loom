//! State machine dialog setup provider dan tambah model di TUI.

use crate::{
    dialogs::{render_list_with_error, render_prompt, DialogAction, DialogState},
    keymap::KeyAction,
    theme::Theme,
};
use loom_core::{
    provider_setup::{chat_base, metadata_from_discovered, validate_model_id},
    AddProviderRequest, Credential, DiscoveredModel, ModelMetadata, Preset, ProviderChoice,
    PRESETS,
};
use ratatui::{layout::Rect, Frame};

const MANUAL_MODEL_ENTRY: &str = "Enter a model ID manually…";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderDialogAction {
    None,
    DiscoverProvider {
        request: AddProviderRequest,
    },
    DiscoverSaved {
        provider_id: String,
    },
    SaveProvider {
        request: AddProviderRequest,
        model: String,
    },
    SaveModel {
        provider_id: String,
        model: String,
    },
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Preset,
    Endpoint,
    Key,
    Detecting,
    Model,
    ManualModel,
    Provider,
}

#[derive(Clone, Debug)]
enum Pending {
    Provider(AddProviderRequest),
    Saved { provider_id: String },
}

pub struct ProviderDialog {
    step: Step,
    pending: Pending,
    preset: Preset,
    endpoint: Option<String>,
    models: Vec<DiscoveredModel>,
    filtered_models: Vec<usize>,
    filtered_choices: Vec<usize>,
    query: String,
    text: String,
    list: DialogState,
    choices: Vec<ProviderChoice>,
    error: Option<String>,
}

impl ProviderDialog {
    pub fn new_add_provider() -> Self {
        Self {
            step: Step::Preset,
            pending: Pending::Provider(AddProviderRequest {
                preset: PRESETS[0],
                endpoint: None,
                id: None,
                credential: Credential::Existing,
            }),
            preset: PRESETS[0],
            endpoint: None,
            models: Vec::new(),
            filtered_models: Vec::new(),
            filtered_choices: Vec::new(),
            query: String::new(),
            text: String::new(),
            list: DialogState::new(PRESETS.len(), 0),
            choices: Vec::new(),
            error: None,
        }
    }

    pub fn new_add_model(providers: Vec<ProviderChoice>) -> Self {
        let first_id = providers
            .first()
            .map(|choice| choice.id.clone())
            .unwrap_or_default();
        let len = providers.len();
        Self {
            step: Step::Provider,
            pending: Pending::Saved {
                provider_id: first_id,
            },
            preset: Preset::Custom,
            endpoint: None,
            models: Vec::new(),
            filtered_models: Vec::new(),
            filtered_choices: (0..len).collect(),
            query: String::new(),
            text: String::new(),
            list: DialogState::new(len, 0),
            choices: providers,
            error: None,
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        if matches!(self.step, Step::Endpoint | Step::Key | Step::ManualModel) {
            self.text.push_str(text);
            self.error = None;
        }
    }

    pub fn handle_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        if matches!(action, KeyAction::Escape | KeyAction::ControlC) {
            return ProviderDialogAction::Cancel;
        }
        match self.step {
            Step::Detecting => ProviderDialogAction::None,
            Step::Preset => self.handle_preset_key(action),
            Step::Provider => self.handle_saved_provider_key(action),
            Step::Endpoint => self.handle_endpoint_key(action),
            Step::Key => self.handle_key_input(action),
            Step::Model => self.handle_model_list_key(action),
            Step::ManualModel => self.handle_manual_model_key(action),
        }
    }

    #[cfg(test)]
    pub fn show_models(&mut self, models: Vec<String>) {
        let discovered = models
            .into_iter()
            .map(|id| DiscoveredModel {
                id,
                ..Default::default()
            })
            .collect();
        self.show_discovered_models(discovered);
    }

    pub fn show_discovered_models(&mut self, models: Vec<DiscoveredModel>) {
        if models.is_empty() {
            self.models.clear();
            self.filtered_models.clear();
            self.query.clear();
            self.text.clear();
            self.step = Step::ManualModel;
            self.error = Some("The endpoint returned no chat models; enter a model ID.".into());
            return;
        }
        self.models = models;
        self.query.clear();
        self.refilter_models();
        self.step = Step::Model;
        self.error = None;
    }

    pub fn selected_metadata(&self) -> ModelMetadata {
        if self.step != Step::Model {
            return ModelMetadata::default();
        }
        self.filtered_models
            .get(self.list.selected())
            .and_then(|&index| self.models.get(index))
            .map(metadata_from_discovered)
            .unwrap_or_default()
    }

    pub fn show_detection_error(&mut self, message: String) {
        self.models.clear();
        self.text.clear();
        self.step = Step::ManualModel;
        self.error = Some(message);
    }

    pub fn save_failed(&mut self, message: String) {
        self.error = Some(message);
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        match self.step {
            Step::Preset => {
                let items: Vec<String> = PRESETS
                    .iter()
                    .map(|preset| preset.label().to_owned())
                    .collect();
                render_list_with_error(
                    frame,
                    area,
                    "Provider",
                    "↑↓ move · Enter select · Esc cancel",
                    &items,
                    self.list.selected(),
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::Provider => {
                let items: Vec<String> = self
                    .filtered_choices
                    .iter()
                    .filter_map(|&index| self.choices.get(index))
                    .map(|choice| match &choice.base_url {
                        Some(url) => format!("{} ({url})", choice.id),
                        None => choice.id.clone(),
                    })
                    .collect();
                let hint = if self.query.is_empty() {
                    "Type to filter · ↑↓ move · Enter select · Esc cancel".to_owned()
                } else {
                    format!(
                        "Filter: {} · ↑↓ move · Enter select · Esc cancel",
                        self.query
                    )
                };
                render_list_with_error(
                    frame,
                    area,
                    "Saved provider",
                    &hint,
                    &items,
                    self.list.selected(),
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::Endpoint => {
                render_prompt(
                    frame,
                    area,
                    "Provider endpoint",
                    "Enter OpenAI-compatible URL (e.g. https://api.example.com/v1) · Esc cancel",
                    &self.text,
                    false,
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::Key => {
                render_prompt(
                    frame,
                    area,
                    "API key",
                    "Enter API key (stored in OS keyring) · Esc cancel",
                    &self.text,
                    true,
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::Detecting => {
                render_list_with_error(
                    frame,
                    area,
                    "Detecting models",
                    "Requesting available models… Esc cancel",
                    &["Detecting models…".to_owned()],
                    0,
                    None,
                    theme,
                );
            }
            Step::Model => {
                let mut items: Vec<String> = self
                    .filtered_models
                    .iter()
                    .filter_map(|&index| self.models.get(index).map(|model| model.id.clone()))
                    .collect();
                items.push(MANUAL_MODEL_ENTRY.to_owned());
                let hint = if self.query.is_empty() {
                    "Type to filter · ↑↓ move · Enter select · Esc cancel".to_owned()
                } else {
                    format!(
                        "Filter: {} · ↑↓ move · Enter select · Esc cancel",
                        self.query
                    )
                };
                render_list_with_error(
                    frame,
                    area,
                    "Models",
                    &hint,
                    &items,
                    self.list.selected(),
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::ManualModel => {
                render_prompt(
                    frame,
                    area,
                    "Model ID",
                    "Enter model ID · Esc cancel",
                    &self.text,
                    false,
                    self.error.as_deref(),
                    theme,
                );
            }
        }
    }

    fn handle_preset_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match self.list.handle_key(action) {
            DialogAction::Select => {
                let Some(preset) = PRESETS.get(self.list.selected()).copied() else {
                    return ProviderDialogAction::None;
                };
                self.preset = preset;
                self.endpoint = None;
                self.text.clear();
                self.error = None;
                if preset == Preset::Custom {
                    self.step = Step::Endpoint;
                    return ProviderDialogAction::None;
                }
                if preset == Preset::Ollama {
                    let request = AddProviderRequest {
                        preset,
                        endpoint: None,
                        id: None,
                        credential: Credential::Existing,
                    };
                    self.pending = Pending::Provider(request.clone());
                    self.step = Step::Detecting;
                    return ProviderDialogAction::DiscoverProvider { request };
                }
                self.step = Step::Key;
                ProviderDialogAction::None
            }
            DialogAction::Cancel => ProviderDialogAction::Cancel,
            DialogAction::None => ProviderDialogAction::None,
        }
    }

    fn handle_saved_provider_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match action {
            KeyAction::Insert(character) => {
                self.query.push(character);
                self.refilter_choices();
                return ProviderDialogAction::None;
            }
            KeyAction::Backspace => {
                if self.query.pop().is_some() {
                    self.refilter_choices();
                }
                return ProviderDialogAction::None;
            }
            _ => {}
        }
        match self.list.handle_key(action) {
            DialogAction::Select => {
                let Some(choice) = self
                    .filtered_choices
                    .get(self.list.selected())
                    .and_then(|&index| self.choices.get(index))
                else {
                    return ProviderDialogAction::None;
                };
                let provider_id = choice.id.clone();
                self.pending = Pending::Saved {
                    provider_id: provider_id.clone(),
                };
                self.query.clear();
                self.step = Step::Detecting;
                self.error = None;
                ProviderDialogAction::DiscoverSaved { provider_id }
            }
            DialogAction::Cancel => ProviderDialogAction::Cancel,
            DialogAction::None => ProviderDialogAction::None,
        }
    }

    fn handle_endpoint_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match action {
            KeyAction::Insert(character) => {
                self.text.push(character);
                self.error = None;
            }
            KeyAction::Backspace => {
                self.text.pop();
                self.error = None;
            }
            KeyAction::Newline | KeyAction::Submit => {
                let endpoint = self.text.trim().to_owned();
                match chat_base(Preset::Custom, Some(&endpoint)) {
                    Ok(_) => {
                        self.endpoint = Some(endpoint);
                        self.text.clear();
                        self.error = None;
                        self.step = Step::Key;
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                    }
                }
            }
            _ => {}
        }
        ProviderDialogAction::None
    }

    fn handle_key_input(&mut self, action: KeyAction) -> ProviderDialogAction {
        match action {
            KeyAction::Insert(character) => {
                self.text.push(character);
                self.error = None;
                ProviderDialogAction::None
            }
            KeyAction::Backspace => {
                self.text.pop();
                self.error = None;
                ProviderDialogAction::None
            }
            KeyAction::Newline | KeyAction::Submit => {
                let key = self.text.trim().to_owned();
                if key.is_empty() {
                    self.error = Some("API key cannot be empty.".into());
                    return ProviderDialogAction::None;
                }
                let request = AddProviderRequest {
                    preset: self.preset,
                    endpoint: self.endpoint.clone(),
                    id: None,
                    credential: Credential::Key(key),
                };
                self.text.clear();
                self.error = None;
                self.pending = Pending::Provider(request.clone());
                self.step = Step::Detecting;
                ProviderDialogAction::DiscoverProvider { request }
            }
            _ => ProviderDialogAction::None,
        }
    }

    fn handle_model_list_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match action {
            KeyAction::Insert(character) => {
                self.query.push(character);
                self.refilter_models();
                return ProviderDialogAction::None;
            }
            KeyAction::Backspace => {
                if self.query.pop().is_some() {
                    self.refilter_models();
                }
                return ProviderDialogAction::None;
            }
            _ => {}
        }
        match self.list.handle_key(action) {
            DialogAction::Select => {
                let selected = self.list.selected();
                if selected >= self.filtered_models.len() {
                    self.text.clear();
                    self.error = None;
                    self.step = Step::ManualModel;
                    return ProviderDialogAction::None;
                }
                let model = self.models[self.filtered_models[selected]].id.clone();
                self.save_action(model)
            }
            DialogAction::Cancel => ProviderDialogAction::Cancel,
            DialogAction::None => ProviderDialogAction::None,
        }
    }

    fn refilter_models(&mut self) {
        let needle = self.query.to_ascii_lowercase();
        self.filtered_models = self
            .models
            .iter()
            .enumerate()
            .filter(|(_, model)| {
                needle.is_empty() || model.id.to_ascii_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.list = DialogState::new(self.filtered_models.len() + 1, 0);
    }

    fn refilter_choices(&mut self) {
        let needle = self.query.to_ascii_lowercase();
        self.filtered_choices = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                needle.is_empty() || choice.id.to_ascii_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.list = DialogState::new(self.filtered_choices.len(), 0);
    }

    fn handle_manual_model_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match action {
            KeyAction::Insert(character) => {
                self.text.push(character);
                self.error = None;
                ProviderDialogAction::None
            }
            KeyAction::Backspace => {
                self.text.pop();
                self.error = None;
                ProviderDialogAction::None
            }
            KeyAction::Newline | KeyAction::Submit => {
                let model = self.text.trim().to_owned();
                if let Err(error) = validate_model_id(&model) {
                    self.error = Some(error.to_string());
                    return ProviderDialogAction::None;
                }
                self.save_action(model)
            }
            _ => ProviderDialogAction::None,
        }
    }

    fn save_action(&self, model: String) -> ProviderDialogAction {
        match &self.pending {
            Pending::Provider(request) => ProviderDialogAction::SaveProvider {
                request: request.clone(),
                model,
            },
            Pending::Saved { provider_id } => ProviderDialogAction::SaveModel {
                provider_id: provider_id.clone(),
                model,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn type_text(dialog: &mut ProviderDialog, text: &str) {
        for character in text.chars() {
            assert_eq!(
                dialog.handle_key(KeyAction::Insert(character)),
                ProviderDialogAction::None
            );
        }
    }

    #[test]
    fn preset_selection_advances_to_a_key_prompt_for_builtin_providers() {
        let mut dialog = ProviderDialog::new_add_provider();
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Key);
        type_text(&mut dialog, "sk-test");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::DiscoverProvider {
                request: AddProviderRequest {
                    preset: Preset::OpenAi,
                    endpoint: None,
                    id: None,
                    credential: Credential::Key("sk-test".into()),
                }
            }
        );
        assert_eq!(dialog.step, Step::Detecting);
    }

    #[test]
    fn ollama_skips_the_key_prompt_and_discovers_immediately() {
        let mut dialog = ProviderDialog::new_add_provider();
        for _ in 0..3 {
            assert_eq!(
                dialog.handle_key(KeyAction::Down),
                ProviderDialogAction::None
            );
        }
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::DiscoverProvider {
                request: AddProviderRequest {
                    preset: Preset::Ollama,
                    endpoint: None,
                    id: None,
                    credential: Credential::Existing,
                }
            }
        );
        assert_eq!(dialog.step, Step::Detecting);
    }

    #[test]
    fn custom_selection_asks_for_an_endpoint_first() {
        let mut dialog = ProviderDialog::new_add_provider();
        for _ in 0..4 {
            assert_eq!(
                dialog.handle_key(KeyAction::Down),
                ProviderDialogAction::None
            );
        }
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Endpoint);

        type_text(&mut dialog, "not-a-url");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Endpoint);
        assert!(dialog.error.is_some());

        dialog.text.clear();
        type_text(&mut dialog, "https://api.example.com/v1");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Key);
    }

    #[test]
    fn empty_or_failed_discovery_switches_to_manual_model_entry() {
        let mut dialog = ProviderDialog::new_add_provider();
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-test");
        dialog.handle_key(KeyAction::Newline);
        assert_eq!(dialog.step, Step::Detecting);

        dialog.show_models(Vec::new());
        assert_eq!(dialog.step, Step::ManualModel);
        assert!(dialog.error.is_some());

        let mut failed = ProviderDialog::new_add_provider();
        failed.handle_key(KeyAction::Newline);
        type_text(&mut failed, "sk-test");
        failed.handle_key(KeyAction::Newline);
        failed.show_detection_error("blocked".into());
        assert_eq!(failed.step, Step::ManualModel);
        assert_eq!(failed.error.as_deref(), Some("blocked"));
    }

    #[test]
    fn model_selection_requests_a_save_with_the_original_request() {
        let mut dialog = ProviderDialog::new_add_provider();
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-test");
        dialog.handle_key(KeyAction::Newline);
        dialog.show_models(vec!["gpt-4o".into(), "gpt-4o-mini".into()]);
        assert_eq!(dialog.step, Step::Model);
        assert_eq!(
            dialog.handle_key(KeyAction::Down),
            ProviderDialogAction::None
        );
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveProvider {
                request: AddProviderRequest {
                    preset: Preset::OpenAi,
                    endpoint: None,
                    id: None,
                    credential: Credential::Key("sk-test".into()),
                },
                model: "gpt-4o-mini".into(),
            }
        );
    }

    #[test]
    fn manual_model_entry_requests_a_save_and_rejects_blank_ids() {
        let mut dialog = ProviderDialog::new_add_provider();
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-test");
        dialog.handle_key(KeyAction::Newline);
        dialog.show_models(vec!["gpt-4o".into()]);
        dialog.handle_key(KeyAction::Down);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::ManualModel);

        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert!(dialog.error.is_some());

        type_text(&mut dialog, "custom-model");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveProvider {
                request: AddProviderRequest {
                    preset: Preset::OpenAi,
                    endpoint: None,
                    id: None,
                    credential: Credential::Key("sk-test".into()),
                },
                model: "custom-model".into(),
            }
        );
    }

    #[test]
    fn escape_cancels_without_a_save() {
        let mut dialog = ProviderDialog::new_add_provider();
        assert_eq!(
            dialog.handle_key(KeyAction::Escape),
            ProviderDialogAction::Cancel
        );
    }

    #[test]
    fn add_model_mode_requests_saved_provider_discovery() {
        let mut dialog = ProviderDialog::new_add_model(vec![ProviderChoice {
            id: "openai".into(),
            base_url: None,
        }]);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::DiscoverSaved {
                provider_id: "openai".into(),
            }
        );
        dialog.show_models(vec!["gpt-4.1".into()]);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveModel {
                provider_id: "openai".into(),
                model: "gpt-4.1".into(),
            }
        );
    }

    #[test]
    fn renders_every_step_with_a_test_backend() {
        let theme = Theme::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        let mut dialog = ProviderDialog::new_add_provider();
        for step in [
            Step::Preset,
            Step::Endpoint,
            Step::Key,
            Step::Detecting,
            Step::Model,
            Step::ManualModel,
        ] {
            dialog.step = step;
            dialog.models = vec![DiscoveredModel {
                id: "gpt-4o".into(),
                ..Default::default()
            }];
            dialog.refilter_models();
            terminal
                .draw(|frame| dialog.render(frame, frame.area(), &theme))
                .unwrap();
        }

        let saved = ProviderDialog::new_add_model(vec![ProviderChoice {
            id: "custom-gw".into(),
            base_url: Some("https://gw.example/v1".into()),
        }]);
        terminal
            .draw(|frame| saved.render(frame, frame.area(), &theme))
            .unwrap();
    }

    #[test]
    fn masks_the_api_key_in_the_backend_buffer() {
        let theme = Theme::default();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut dialog = ProviderDialog::new_add_provider();
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-secret");
        terminal
            .draw(|frame| dialog.render(frame, frame.area(), &theme))
            .unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!rendered.contains("sk-secret"), "{rendered}");
        assert!(rendered.contains('•'), "{rendered}");
    }

    #[test]
    fn filters_detected_models_by_substring() {
        let mut dialog = ProviderDialog::new_add_provider();
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-test");
        dialog.handle_key(KeyAction::Newline);
        dialog.show_models(vec!["gpt-4o".into(), "claude-sonnet-4".into()]);
        type_text(&mut dialog, "son");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveProvider {
                request: AddProviderRequest {
                    preset: Preset::OpenAi,
                    endpoint: None,
                    id: None,
                    credential: Credential::Key("sk-test".into()),
                },
                model: "claude-sonnet-4".into(),
            }
        );
    }
}
