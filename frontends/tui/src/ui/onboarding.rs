//! Interactive `/init` first-run onboarding wizard (provider, model, theme).

#![cfg_attr(not(test), allow(dead_code))]

use crate::theme::{Theme, ThemePreset};
use crossterm::event::KeyCode;
use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};
use std::{fs, io, path::Path};

pub const PROVIDERS: &[&str] = &["ollama", "openai", "anthropic", "gemini"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingStep {
    Provider,
    Model,
    Theme,
    Confirm,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnboardingAction {
    None,
    Cancel,
    Complete {
        provider: String,
        model: String,
        theme: ThemePreset,
    },
}

#[derive(Clone, Debug)]
pub struct OnboardingState {
    pub step: OnboardingStep,
    pub provider_idx: usize,
    pub model: String,
    pub theme_idx: usize,
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self::new()
    }
}

impl OnboardingState {
    pub fn new() -> Self {
        Self {
            step: OnboardingStep::Provider,
            provider_idx: 0,
            model: "qwen2.5-coder".into(),
            theme_idx: 0,
        }
    }

    pub fn selected_provider(&self) -> &'static str {
        PROVIDERS[self.provider_idx.min(PROVIDERS.len() - 1)]
    }

    pub fn selected_theme(&self) -> ThemePreset {
        ThemePreset::ALL[self.theme_idx.min(ThemePreset::ALL.len() - 1)]
    }

    pub fn handle_key(&mut self, code: KeyCode) -> OnboardingAction {
        match code {
            KeyCode::Esc => return OnboardingAction::Cancel,
            _ => {}
        }

        match self.step {
            OnboardingStep::Provider => match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.provider_idx = self.provider_idx.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.provider_idx = (self.provider_idx + 1).min(PROVIDERS.len() - 1);
                }
                KeyCode::Enter => self.step = OnboardingStep::Model,
                _ => {}
            },
            OnboardingStep::Model => match code {
                KeyCode::Backspace => {
                    self.model.pop();
                }
                KeyCode::Char(ch) => self.model.push(ch),
                KeyCode::Enter => {
                    if !self.model.trim().is_empty() {
                        self.step = OnboardingStep::Theme;
                    }
                }
                _ => {}
            },
            OnboardingStep::Theme => match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.theme_idx = self.theme_idx.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.theme_idx = (self.theme_idx + 1).min(ThemePreset::ALL.len() - 1);
                }
                KeyCode::Enter => self.step = OnboardingStep::Confirm,
                _ => {}
            },
            OnboardingStep::Confirm => {
                if code == KeyCode::Enter {
                    return OnboardingAction::Complete {
                        provider: self.selected_provider().into(),
                        model: self.model.trim().to_owned(),
                        theme: self.selected_theme(),
                    };
                }
            }
        }
        OnboardingAction::None
    }
}

/// Write non-secret provider/model/theme config files safely.
pub fn write_onboarding_config(
    config_dir: &Path,
    provider: &str,
    model: &str,
    theme: ThemePreset,
) -> io::Result<()> {
    fs::create_dir_all(config_dir)?;
    let config_toml = format!(
        "version = 1\ndefault_model = \"{model}\"\n\n[providers.{provider}]\n\n[models.\"{model}\"]\nprovider = \"{provider}\"\n"
    );
    let theme_toml = format!("preset = \"{}\"\n", theme.name());
    fs::write(config_dir.join("config.toml"), config_toml)?;
    fs::write(config_dir.join("theme.toml"), theme_toml)?;
    Ok(())
}

pub fn render_onboarding(frame: &mut Frame, area: Rect, state: &OnboardingState, theme: &Theme) {
    let width = area.width.clamp(24, 64).min(area.width);
    let height = area.height.clamp(8, 14).min(area.height);
    let modal = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, modal);
    let block = Block::default()
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled("Nonius Setup (/init)", theme.title),
            Span::raw(" "),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_focused)
        .padding(Padding::horizontal(1));

    let mut lines = Vec::new();
    let divider = "─".repeat(width.saturating_sub(4) as usize);
    let row_bg = if theme.title.fg.is_some() {
        ratatui::style::Color::Rgb(34, 46, 62)
    } else {
        ratatui::style::Color::Reset
    };
    lines.push(Line::from(Span::styled(divider.clone(), theme.muted)));
    match state.step {
        OnboardingStep::Provider => {
            lines.push(Line::from(Span::styled(
                "Step 1/4: Select provider",
                theme.heading,
            )));
            for (i, p) in PROVIDERS.iter().enumerate() {
                let style = if i == state.provider_idx {
                    theme.border_focused.bg(row_bg).add_modifier(Modifier::BOLD)
                } else {
                    theme.assistant
                };
                let prefix = if i == state.provider_idx {
                    "› "
                } else {
                    "  "
                };
                lines.push(Line::from(Span::styled(format!("{prefix}{p}"), style)));
            }
        }
        OnboardingStep::Model => {
            lines.push(Line::from(Span::styled(
                "Step 2/4: Default model ID",
                theme.heading,
            )));
            lines.push(Line::from(Span::styled(
                format!("› {}▌", state.model),
                theme.assistant,
            )));
        }
        OnboardingStep::Theme => {
            lines.push(Line::from(Span::styled(
                "Step 3/4: Select theme",
                theme.heading,
            )));
            for (i, preset) in ThemePreset::ALL.iter().enumerate() {
                let style = if i == state.theme_idx {
                    theme.border_focused.bg(row_bg).add_modifier(Modifier::BOLD)
                } else {
                    theme.assistant
                };
                let prefix = if i == state.theme_idx { "› " } else { "  " };
                lines.push(Line::from(Span::styled(
                    format!("{prefix}{}", preset.name()),
                    style,
                )));
            }
        }
        OnboardingStep::Confirm => {
            lines.push(Line::from(Span::styled(
                "Step 4/4: Confirm setup",
                theme.heading,
            )));
            lines.push(Line::from(Span::styled(
                format!("Provider: {}", state.selected_provider()),
                theme.assistant,
            )));
            lines.push(Line::from(Span::styled(
                format!("Model:    {}", state.model.trim()),
                theme.assistant,
            )));
            lines.push(Line::from(Span::styled(
                format!("Theme:    {}", state.selected_theme().name()),
                theme.assistant,
            )));
        }
    }
    lines.push(Line::from(Span::styled(divider, theme.muted)));
    lines.push(Line::from(Span::styled(
        "↑↓ choose · Enter next/save · Esc cancel",
        theme.muted,
    )));

    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        modal,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn wizard_completes_all_steps() {
        let mut state = OnboardingState::new();
        assert_eq!(state.step, OnboardingStep::Provider);
        assert_eq!(state.handle_key(KeyCode::Down), OnboardingAction::None);
        assert_eq!(state.selected_provider(), "openai");
        assert_eq!(state.handle_key(KeyCode::Enter), OnboardingAction::None);
        assert_eq!(state.step, OnboardingStep::Model);
        assert_eq!(state.handle_key(KeyCode::Enter), OnboardingAction::None);
        assert_eq!(state.step, OnboardingStep::Theme);
        assert_eq!(state.handle_key(KeyCode::Down), OnboardingAction::None);
        assert_eq!(state.handle_key(KeyCode::Enter), OnboardingAction::None);
        assert_eq!(state.step, OnboardingStep::Confirm);
        assert_eq!(
            state.handle_key(KeyCode::Enter),
            OnboardingAction::Complete {
                provider: "openai".into(),
                model: "qwen2.5-coder".into(),
                theme: ThemePreset::Light,
            }
        );
    }

    #[test]
    fn writes_config_without_secrets() {
        let dir = std::env::temp_dir().join(format!("nonius-onboard-{}", std::process::id()));
        write_onboarding_config(&dir, "ollama", "qwen2.5-coder", ThemePreset::Gruvbox).unwrap();
        let cfg = fs::read_to_string(dir.join("config.toml")).unwrap();
        let theme = fs::read_to_string(dir.join("theme.toml")).unwrap();
        assert!(cfg.contains("provider = \"ollama\""));
        assert!(!cfg.contains("api_key"));
        assert!(theme.contains("preset = \"gruvbox\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_onboarding_modal() {
        let state = OnboardingState::new();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_onboarding(frame, frame.area(), &state, &Theme::default()))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Nonius Setup (/init)"));
        assert!(text.contains("ollama"));
    }
}
