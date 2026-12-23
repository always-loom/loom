//! State machine for provider setup and adding models in the TUI.

use crate::{
    dialogs::{render_list_with_error, render_prompt, DialogAction, DialogState},
    keymap::KeyAction,
    theme::Theme,
};
use nonius_core::{
    provider_setup::{chat_base, metadata_from_discovered, validate_model_id},
    AddProviderRequest, Credential, DiscoveredModel, ModelMetadata, Preset, ProviderChoice,
};
use ratatui::{layout::Rect, Frame};

const ADD_PROVIDER_ENTRY: &str = "Add provider…";
const MANUAL_MODEL_ENTRY: &str = "Enter a model ID manually…";
const CUSTOM_PRESETS: [Preset; 4] = [
    Preset::Custom,
    Preset::CustomAnthropic,
    Preset::Gemini,
    Preset::Ollama,
];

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
    SaveMany {
        provider: Option<AddProviderRequest>,
        provider_id: Option<String>,
        models: Vec<(String, ModelMetadata)>,
    },
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Name,
    Endpoint,
    Protocol,
    CredentialSource,
    Key,
    Environment,
    Detecting,
    Model,
    ManualModel,
    ConfirmManualModel,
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
    selected_models: std::collections::HashSet<usize>,
    manual_model: Option<String>,
    detection_failed: bool,
    error: Option<String>,
}

impl ProviderDialog {
    pub fn new_add_provider() -> Self {
        Self {
            step: Step::Name,
            pending: Pending::Provider(AddProviderRequest {
                preset: Preset::Custom,
                endpoint: None,
                id: None,
                credential: Credential::Existing,
            }),
            preset: Preset::Custom,
            endpoint: None,
            models: Vec::new(),
            filtered_models: Vec::new(),
            filtered_choices: Vec::new(),
            query: String::new(),
            text: String::new(),
            list: DialogState::new(0, 0),
            choices: Vec::new(),
            selected_models: std::collections::HashSet::new(),
            manual_model: None,
            detection_failed: false,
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
            list: DialogState::new(len + 1, 0),
            choices: providers,
            selected_models: std::collections::HashSet::new(),
            manual_model: None,
            detection_failed: false,
            error: None,
        }
    }

    pub fn new_manage_providers(providers: Vec<ProviderChoice>) -> Self {
        Self::new_add_model(providers)
    }

    pub fn insert_text(&mut self, text: &str) {
        if matches!(
            self.step,
            Step::Name | Step::Endpoint | Step::Key | Step::Environment | Step::ManualModel
        ) {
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
            Step::Name => self.handle_name_key(action),
            Step::Provider => self.handle_saved_provider_key(action),
            Step::Endpoint => self.handle_endpoint_key(action),
            Step::Protocol => self.handle_protocol_key(action),
            Step::CredentialSource => self.handle_credential_source_key(action),
            Step::Key => self.handle_key_input(action),
            Step::Environment => self.handle_environment_key(action),
            Step::Model => self.handle_model_list_key(action),
            Step::ManualModel => self.handle_manual_model_key(action),
            Step::ConfirmManualModel => self.handle_manual_model_confirmation(action),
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
            self.detection_failed = true;
            self.error = Some("The endpoint returned no chat models; enter a model ID.".into());
            return;
        }
        self.models = models;
        self.selected_models.clear();
        self.query.clear();
        self.refilter_models();
        self.step = Step::Model;
        self.detection_failed = false;
        self.error = None;
    }

    pub fn selected_metadata(&self) -> ModelMetadata {
        if self.step != Step::Model {
            return ModelMetadata::default();
        }
        let index = if self.selected_models.len() == 1 {
            self.selected_models.iter().next().copied()
        } else {
            self.filtered_models.get(self.list.selected()).copied()
        };
        index
            .and_then(|index| self.models.get(index))
            .map(metadata_from_discovered)
            .unwrap_or_default()
    }

    pub fn show_detection_error(&mut self, message: String) {
        self.models.clear();
        self.text.clear();
        self.step = Step::ManualModel;
        self.detection_failed = true;
        self.error = Some(message);
    }

    pub fn save_failed(&mut self, message: String) {
        self.error = Some(message);
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        match self.step {
            Step::Provider => {
                let mut items: Vec<String> = self
                    .filtered_choices
                    .iter()
                    .filter_map(|&index| self.choices.get(index))
                    .map(|choice| match &choice.base_url {
                        Some(url) => format!("{} ({url})", choice.id),
                        None => choice.id.clone(),
                    })
                    .collect();
                items.push(ADD_PROVIDER_ENTRY.into());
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
            Step::Name => {
                render_prompt(
                    frame,
                    area,
                    "Provider name",
                    "Provider ID · Enter continue · Esc cancel",
                    &self.text,
                    false,
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::Endpoint => {
                render_prompt(
                    frame,
                    area,
                    "Provider endpoint",
                    "Enter endpoint URL · leave blank for built-in Gemini/Ollama · Enter continue · Esc cancel",
                    &self.text,
                    false,
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::Protocol => {
                let items: Vec<String> = CUSTOM_PRESETS
                    .iter()
                    .map(|preset| preset.label().to_owned())
                    .collect();
                render_list_with_error(
                    frame,
                    area,
                    "Provider protocol",
                    "Choose endpoint protocol · Enter select · Esc cancel",
                    &items,
                    self.list.selected(),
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
            Step::CredentialSource => render_list_with_error(
                frame,
                area,
                "API key source",
                "Choose how Nonius gets the API key · Enter select · Esc cancel",
                &[
                    "Enter API key (store in OS keyring)".to_owned(),
                    "Use environment variable".to_owned(),
                ],
                self.list.selected(),
                self.error.as_deref(),
                theme,
            ),
            Step::Environment => render_prompt(
                frame,
                area,
                "API key environment variable",
                "Enter variable name (for example API_KEY) · Enter continue · Esc cancel",
                &self.text,
                false,
                self.error.as_deref(),
                theme,
            ),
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
                    .filter_map(|&index| {
                        self.models.get(index).map(|model| {
                            format!(
                                "{} {}",
                                if self.selected_models.contains(&index) {
                                    "[x]"
                                } else {
                                    "[ ]"
                                },
                                model.id
                            )
                        })
                    })
                    .collect();
                items.push(MANUAL_MODEL_ENTRY.to_owned());
                let hint = if self.query.is_empty() {
                    "Type to filter · ↑↓ move · Space toggle · Enter save · Esc cancel".to_owned()
                } else {
                    format!(
                        "Filter: {} · ↑↓ move · Space toggle · Enter save · Esc cancel",
                        self.query
                    )
                };
                render_list_with_error(
                    frame,
                    area,
                    "Models · Space toggle · Enter save selected (or all)",
                    &hint,
                    &items,
                    self.list.selected(),
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::ManualModel => {
                let hint = if self.detection_failed {
                    "Detection failed. Enter ID, then confirm save without connection check · Esc cancel"
                } else {
                    "Enter model ID · Esc cancel"
                };
                render_prompt(
                    frame,
                    area,
                    "Model ID",
                    hint,
                    &self.text,
                    false,
                    self.error.as_deref(),
                    theme,
                );
            }
            Step::ConfirmManualModel => render_list_with_error(
                frame,
                area,
                "Connection not verified",
                "Choose whether to save model ID or retry detection · Esc cancel",
                &[
                    "Save model without verifying connection".to_owned(),
                    "Retry detection".to_owned(),
                ],
                self.list.selected(),
                self.error.as_deref(),
                theme,
            ),
        }
    }

    fn handle_name_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match action {
            KeyAction::Insert(character) => self.text.push(character),
            KeyAction::Backspace => {
                self.text.pop();
            }
            KeyAction::Newline | KeyAction::Submit => {
                let id = self.text.trim();
                if id.is_empty()
                    || !id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                {
                    self.error = Some("Use letters, digits, '-' or '_' for provider name.".into());
                    return ProviderDialogAction::None;
                }
                self.pending = Pending::Provider(AddProviderRequest {
                    preset: self.preset,
                    endpoint: None,
                    id: Some(id.to_owned()),
                    credential: Credential::Existing,
                });
                self.text.clear();
                self.step = Step::Endpoint;
            }
            _ => {}
        }
        ProviderDialogAction::None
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
                if self.list.selected() == self.filtered_choices.len() {
                    *self = Self::new_add_provider();
                    return ProviderDialogAction::None;
                }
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
                if endpoint.is_empty() {
                    self.endpoint = None;
                    self.text.clear();
                    self.error = None;
                    self.list = DialogState::new(CUSTOM_PRESETS.len(), 0);
                    self.step = Step::Protocol;
                    return ProviderDialogAction::None;
                }
                match chat_base(Preset::Custom, Some(&endpoint)) {
                    Ok(_) => {
                        self.endpoint = Some(endpoint);
                        self.text.clear();
                        self.error = None;
                        self.list = DialogState::new(CUSTOM_PRESETS.len(), 0);
                        self.step = Step::Protocol;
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

    fn handle_protocol_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match self.list.handle_key(action) {
            DialogAction::Select => {
                let Some(preset) = CUSTOM_PRESETS.get(self.list.selected()).copied() else {
                    return ProviderDialogAction::None;
                };
                let provider_id = match &self.pending {
                    Pending::Provider(request) => request.id.as_deref(),
                    Pending::Saved { .. } => None,
                };
                if let Some(fixed_id) = preset
                    .fixed_id()
                    .filter(|fixed| provider_id != Some(*fixed))
                {
                    self.text = match &self.pending {
                        Pending::Provider(request) => request.id.clone().unwrap_or_default(),
                        Pending::Saved { .. } => String::new(),
                    };
                    self.step = Step::Name;
                    self.error = Some(
                        format!("{} uses fixed provider ID '{fixed_id}'; enter '{fixed_id}' as provider name.", preset.label()),
                    );
                    return ProviderDialogAction::None;
                }
                if let Err(error) = chat_base(preset, self.endpoint.as_deref()) {
                    self.error = Some(error.to_string());
                    self.text = self.endpoint.clone().unwrap_or_default();
                    self.step = Step::Endpoint;
                    return ProviderDialogAction::None;
                }
                self.preset = preset;
                self.error = None;
                if preset == Preset::Ollama {
                    let request = AddProviderRequest {
                        preset,
                        endpoint: self.endpoint.clone(),
                        id: None,
                        credential: Credential::Existing,
                    };
                    self.pending = Pending::Provider(request.clone());
                    self.step = Step::Detecting;
                    return ProviderDialogAction::DiscoverProvider { request };
                }
                self.list = DialogState::new(2, 0);
                self.step = Step::CredentialSource;
                ProviderDialogAction::None
            }
            DialogAction::Cancel => ProviderDialogAction::Cancel,
            DialogAction::None => ProviderDialogAction::None,
        }
    }

    fn handle_credential_source_key(&mut self, action: KeyAction) -> ProviderDialogAction {
        match self.list.handle_key(action) {
            DialogAction::Select if self.list.selected() == 0 => {
                self.text.clear();
                self.step = Step::Key;
                ProviderDialogAction::None
            }
            DialogAction::Select => {
                self.text.clear();
                self.step = Step::Environment;
                ProviderDialogAction::None
            }
            DialogAction::Cancel => ProviderDialogAction::Cancel,
            DialogAction::None => ProviderDialogAction::None,
        }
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
                    id: match &self.pending {
                        Pending::Provider(request) => request.id.clone(),
                        Pending::Saved { .. } => None,
                    },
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

    fn handle_environment_key(&mut self, action: KeyAction) -> ProviderDialogAction {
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
                let variable = self.text.trim().to_owned();
                if !valid_environment_name(&variable) {
                    self.error = Some("Use a valid environment variable name.".into());
                    return ProviderDialogAction::None;
                }
                let request = AddProviderRequest {
                    preset: self.preset,
                    endpoint: self.endpoint.clone(),
                    id: match &self.pending {
                        Pending::Provider(request) => request.id.clone(),
                        Pending::Saved { .. } => None,
                    },
                    credential: Credential::Env(variable),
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
            KeyAction::Insert(' ') => {
                if let Some(&index) = self.filtered_models.get(self.list.selected()) {
                    if !self.selected_models.insert(index) {
                        self.selected_models.remove(&index);
                    }
                }
                return ProviderDialogAction::None;
            }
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
                let indices: Vec<usize> = if self.selected_models.is_empty() {
                    (0..self.models.len()).collect()
                } else {
                    let mut indices: Vec<_> = self.selected_models.iter().copied().collect();
                    indices.sort_unstable();
                    indices
                };
                if indices.len() == 1 {
                    return self.save_action(self.models[indices[0]].id.clone());
                }
                let models = indices
                    .into_iter()
                    .map(|index| {
                        let model = &self.models[index];
                        (model.id.clone(), metadata_from_discovered(model))
                    })
                    .collect();
                match &self.pending {
                    Pending::Provider(request) => ProviderDialogAction::SaveMany {
                        provider: Some(request.clone()),
                        provider_id: None,
                        models,
                    },
                    Pending::Saved { provider_id } => ProviderDialogAction::SaveMany {
                        provider: None,
                        provider_id: Some(provider_id.clone()),
                        models,
                    },
                }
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
        self.list = DialogState::new(self.filtered_choices.len() + 1, 0);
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
                if !self.detection_failed {
                    return self.save_action(model);
                }
                self.manual_model = Some(model);
                self.step = Step::ConfirmManualModel;
                self.list = DialogState::new(2, 0);
                ProviderDialogAction::None
            }
            _ => ProviderDialogAction::None,
        }
    }

    fn handle_manual_model_confirmation(&mut self, action: KeyAction) -> ProviderDialogAction {
        match self.list.handle_key(action) {
            DialogAction::Select if self.list.selected() == 0 => self
                .manual_model
                .take()
                .map(|model| self.save_action(model))
                .unwrap_or(ProviderDialogAction::None),
            DialogAction::Select => match &self.pending {
                Pending::Provider(request) => {
                    self.step = Step::Detecting;
                    ProviderDialogAction::DiscoverProvider {
                        request: request.clone(),
                    }
                }
                Pending::Saved { provider_id } => {
                    self.step = Step::Detecting;
                    ProviderDialogAction::DiscoverSaved {
                        provider_id: provider_id.clone(),
                    }
                }
            },
            DialogAction::Cancel => ProviderDialogAction::Cancel,
            DialogAction::None => ProviderDialogAction::None,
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

fn valid_environment_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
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
    fn add_provider_starts_with_name_then_endpoint_key_and_models() {
        let mut dialog = ProviderDialog::new_add_provider();
        assert_eq!(dialog.step, Step::Name);
        type_text(&mut dialog, "custom-gw");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Endpoint);
        type_text(&mut dialog, "https://api.example.com/v1");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Protocol);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::CredentialSource);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::Key);
        type_text(&mut dialog, "sk-custom");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::DiscoverProvider {
                request: AddProviderRequest {
                    preset: Preset::Custom,
                    endpoint: Some("https://api.example.com/v1".into()),
                    id: Some("custom-gw".into()),
                    credential: Credential::Key("sk-custom".into()),
                }
            }
        );
        assert_eq!(dialog.step, Step::Detecting);
    }

    #[test]
    fn adds_gemini_with_an_environment_key() {
        let mut dialog = ProviderDialog::new_add_provider();
        type_text(&mut dialog, "gemini");
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Down);
        dialog.handle_key(KeyAction::Down);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(dialog.step, Step::CredentialSource);

        dialog.handle_key(KeyAction::Down);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        type_text(&mut dialog, "GEMINI_API_KEY");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::DiscoverProvider {
                request: AddProviderRequest {
                    preset: Preset::Gemini,
                    endpoint: None,
                    id: Some("gemini".into()),
                    credential: Credential::Env("GEMINI_API_KEY".into()),
                }
            }
        );
    }

    #[test]
    fn rejects_invalid_environment_variable_names() {
        let mut dialog = ProviderDialog::new_add_provider();
        dialog.step = Step::Environment;
        type_text(&mut dialog, "1BAD-NAME");
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert!(dialog.error.is_some());
        assert_eq!(dialog.step, Step::Environment);
    }

    #[test]
    fn empty_or_failed_discovery_switches_to_manual_model_entry() {
        let mut dialog = ProviderDialog::new_add_provider();
        type_text(&mut dialog, "custom-gw");
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "https://api.example.com/v1");
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-test");
        dialog.handle_key(KeyAction::Newline);
        assert_eq!(dialog.step, Step::Detecting);

        dialog.show_models(Vec::new());
        assert_eq!(dialog.step, Step::ManualModel);
        assert!(dialog.error.is_some());

        let mut failed = ProviderDialog::new_add_provider();
        type_text(&mut failed, "custom-gw");
        failed.handle_key(KeyAction::Newline);
        type_text(&mut failed, "https://api.example.com/v1");
        failed.handle_key(KeyAction::Newline);
        failed.handle_key(KeyAction::Newline);
        failed.handle_key(KeyAction::Newline);
        type_text(&mut failed, "sk-test");
        failed.handle_key(KeyAction::Newline);
        failed.show_detection_error("blocked".into());
        assert_eq!(failed.step, Step::ManualModel);
        assert_eq!(failed.error.as_deref(), Some("blocked"));
        type_text(&mut failed, "custom-model");
        assert_eq!(
            failed.handle_key(KeyAction::Newline),
            ProviderDialogAction::None
        );
        assert_eq!(failed.step, Step::ConfirmManualModel);
        assert!(matches!(
            failed.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveProvider { model, .. } if model == "custom-model"
        ));
    }

    #[test]
    fn model_selection_requests_a_save_with_the_original_request() {
        let mut dialog = ProviderDialog::new_add_provider();
        type_text(&mut dialog, "custom-gw");
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "https://api.example.com/v1");
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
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
            dialog.handle_key(KeyAction::Insert(' ')),
            ProviderDialogAction::None
        );
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveProvider {
                request: AddProviderRequest {
                    preset: Preset::Custom,
                    endpoint: Some("https://api.example.com/v1".into()),
                    id: Some("custom-gw".into()),
                    credential: Credential::Key("sk-test".into()),
                },
                model: "gpt-4o-mini".into(),
            }
        );
    }

    #[test]
    fn manual_model_entry_requests_a_save_and_rejects_blank_ids() {
        let mut dialog = ProviderDialog::new_add_provider();
        type_text(&mut dialog, "custom-gw");
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "https://api.example.com/v1");
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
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
                    preset: Preset::Custom,
                    endpoint: Some("https://api.example.com/v1".into()),
                    id: Some("custom-gw".into()),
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
            Step::Name,
            Step::Endpoint,
            Step::Protocol,
            Step::CredentialSource,
            Step::Key,
            Step::Environment,
            Step::Detecting,
            Step::Model,
            Step::ManualModel,
            Step::ConfirmManualModel,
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
        type_text(&mut dialog, "custom-gw");
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "https://api.example.com/v1");
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Insert('s'));
        type_text(&mut dialog, "k-secret");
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
        type_text(&mut dialog, "custom-gw");
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "https://api.example.com/v1");
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        dialog.handle_key(KeyAction::Newline);
        type_text(&mut dialog, "sk-test");
        dialog.handle_key(KeyAction::Newline);
        dialog.show_models(vec!["gpt-4o".into(), "claude-sonnet-4".into()]);
        type_text(&mut dialog, "son");
        assert_eq!(
            dialog.handle_key(KeyAction::Insert(' ')),
            ProviderDialogAction::None
        );
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveProvider {
                request: AddProviderRequest {
                    preset: Preset::Custom,
                    endpoint: Some("https://api.example.com/v1".into()),
                    id: Some("custom-gw".into()),
                    credential: Credential::Key("sk-test".into()),
                },
                model: "claude-sonnet-4".into(),
            }
        );
    }

    #[test]
    fn enter_without_selection_saves_all_discovered_models() {
        let mut dialog = ProviderDialog::new_add_model(vec![ProviderChoice {
            id: "gateway".into(),
            base_url: Some("https://example.com/v1".into()),
        }]);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::DiscoverSaved {
                provider_id: "gateway".into()
            }
        );
        dialog.show_models(vec!["model-a".into(), "model-b".into()]);
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveMany {
                provider: None,
                provider_id: Some("gateway".into()),
                models: vec![
                    ("model-a".into(), ModelMetadata::default()),
                    ("model-b".into(), ModelMetadata::default()),
                ],
            }
        );
    }

    #[test]
    fn space_selects_multiple_models_even_after_filtering() {
        let mut dialog = ProviderDialog::new_add_model(vec![ProviderChoice {
            id: "gateway".into(),
            base_url: None,
        }]);
        dialog.handle_key(KeyAction::Newline);
        dialog.show_models(vec!["one".into(), "two".into(), "three".into()]);
        dialog.handle_key(KeyAction::Insert(' '));
        for character in "thr".chars() {
            dialog.handle_key(KeyAction::Insert(character));
        }
        dialog.handle_key(KeyAction::Insert(' '));
        assert_eq!(
            dialog.handle_key(KeyAction::Newline),
            ProviderDialogAction::SaveMany {
                provider: None,
                provider_id: Some("gateway".into()),
                models: vec![
                    ("one".into(), ModelMetadata::default()),
                    ("three".into(), ModelMetadata::default()),
                ],
            }
        );
    }
}
