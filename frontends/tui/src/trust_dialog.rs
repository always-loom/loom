//! Interactive modal prompt asking whether to trust project-level config.

use crate::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ratatui::{
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const PROJECT_CONFIG_FILES: [&str; 2] = [".nonius/config.toml", "nonius.toml"];
const TRUST_ENV_VAR: &str = "NONIUS_TRUST_PROJECT_CONFIG";

/// User decision from the workspace trust prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustDecision {
    Trust,
    KeepUntrusted,
}

/// State for the startup workspace trust confirmation dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustPrompt {
    pub workspace: PathBuf,
    pub active: bool,
}

impl TrustPrompt {
    pub fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            active: true,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<TrustDecision> {
        if !self.active || !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return None;
        }
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.active = false;
                Some(TrustDecision::Trust)
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.active = false;
                Some(TrustDecision::KeepUntrusted)
            }
            _ => None,
        }
    }

    pub fn render_trust_prompt(&self, frame: &mut Frame) {
        if !self.active {
            return;
        }
        let theme = Theme::default();
        let area = frame.area();
        let width = (area.width * 72 / 100).max(20).min(area.width);
        let height = 9u16.min(area.height);
        let rect = Rect {
            x: area.x + (area.width.saturating_sub(width)) / 2,
            y: area.y + (area.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        frame.render_widget(Clear, rect);

        let lines = vec![
            Line::from(Span::styled(
                "This workspace contains project configuration that can execute code:",
                theme.assistant,
            )),
            Line::from(Span::styled(
                "  hooks, custom_tools, or mcp servers",
                theme.notice,
            )),
            Line::from(""),
            Line::from(Span::styled(
                format!("Workspace: {}", self.workspace.display()),
                theme.muted,
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Press [Y] to trust and save, or [N / Esc] to keep untrusted.",
                theme.user,
            )),
        ];
        let block = Block::default()
            .style(Style::default().bg(Color::Reset))
            .title(Line::from(vec![
                Span::raw(" "),
                Span::styled("Workspace Trust", theme.title),
                Span::raw(" "),
            ]))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .padding(Padding::horizontal(1))
            .border_style(theme.border_plan);
        frame.render_widget(
            Paragraph::new(lines)
                .block(block)
                .wrap(Wrap { trim: false }),
            rect,
        );
    }
}

/// Return whether the workspace defines project config sections that require trust.
pub fn has_project_config_risks(workspace: &Path) -> bool {
    PROJECT_CONFIG_FILES.iter().any(|relative| {
        let path = workspace.join(relative);
        fs::read_to_string(path)
            .map(|content| content_has_risky_section(&content))
            .unwrap_or(false)
    })
}

/// Return whether the TUI should prompt to trust `workspace` on startup.
pub fn should_prompt_workspace_trust(data_home: Option<&Path>, workspace: &Path) -> bool {
    let env_value = std::env::var(TRUST_ENV_VAR).ok();
    should_prompt_workspace_trust_with_env(data_home, workspace, env_value.as_deref())
}

fn should_prompt_workspace_trust_with_env(
    data_home: Option<&Path>,
    workspace: &Path,
    env_value: Option<&str>,
) -> bool {
    if env_value.is_some_and(|value| {
        let trimmed = value.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    }) {
        return false;
    }
    let Some(home) = data_home else {
        return false;
    };
    has_project_config_risks(workspace) && !nonius_core::is_workspace_trusted(home, workspace)
}

fn content_has_risky_section(content: &str) -> bool {
    content.lines().any(|raw| {
        let line = strip_inline_comment(raw).trim();
        if line.is_empty() {
            return false;
        }
        if line.starts_with('[') {
            let header = if let Some(rest) = line.strip_prefix("[[") {
                rest.split("]]").next()
            } else if let Some(rest) = line.strip_prefix('[') {
                rest.split(']').next()
            } else {
                None
            };
            return header.is_some_and(|name| is_risky_key(name.trim()));
        }
        line.split_once('=')
            .is_some_and(|(key, _)| is_risky_key(key.trim()))
    })
}

fn is_risky_key(name: &str) -> bool {
    let root = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .trim_matches('\'');
    matches!(root, "hooks" | "custom_tools" | "mcp")
}

fn strip_inline_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "nonius-tui-trust-{prefix}-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn trust_prompt_handles_y_n_and_esc() {
        let mut prompt = TrustPrompt::new(PathBuf::from("/tmp/project"));
        assert_eq!(
            prompt.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            None
        );
        assert!(prompt.active);
        assert_eq!(
            prompt.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
            Some(TrustDecision::Trust)
        );
        assert!(!prompt.active);
        assert_eq!(
            prompt.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
            None
        );

        let mut upper = TrustPrompt::new(PathBuf::from("/tmp/project"));
        assert_eq!(
            upper.handle_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT)),
            Some(TrustDecision::Trust)
        );

        let mut deny = TrustPrompt::new(PathBuf::from("/tmp/project"));
        assert_eq!(
            deny.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
            Some(TrustDecision::KeepUntrusted)
        );

        let mut deny_upper = TrustPrompt::new(PathBuf::from("/tmp/project"));
        assert_eq!(
            deny_upper.handle_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT)),
            Some(TrustDecision::KeepUntrusted)
        );

        let mut esc = TrustPrompt::new(PathBuf::from("/tmp/project"));
        assert_eq!(
            esc.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Some(TrustDecision::KeepUntrusted)
        );
    }

    #[test]
    fn has_project_config_risks_detects_hooks_tools_and_mcp() {
        let ws = TempDir::new("risks");
        assert!(!has_project_config_risks(&ws.0));

        fs::write(ws.0.join("nonius.toml"), "model = \"safe\"\n# [hooks]\n").unwrap();
        assert!(!has_project_config_risks(&ws.0));

        fs::write(ws.0.join("nonius.toml"), "[hooks]\npost_write = \"echo\"\n").unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(ws.0.join("nonius.toml"), "[[hooks]]\nevent = \"stop\"\n").unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::remove_file(ws.0.join("nonius.toml")).unwrap();
        fs::create_dir_all(ws.0.join(".nonius")).unwrap();
        fs::write(
            ws.0.join(".nonius/config.toml"),
            "[custom_tools.lint]\ncommand = \"cargo\"\n",
        )
        .unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(
            ws.0.join(".nonius/config.toml"),
            "[[custom_tools]]\nname = \"lint\"\n",
        )
        .unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(
            ws.0.join(".nonius/config.toml"),
            "[mcp.servers.fs]\ncommand = \"npx\"\n",
        )
        .unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(ws.0.join(".nonius/config.toml"), "[mcp]\nenabled = true\n").unwrap();
        assert!(has_project_config_risks(&ws.0));
    }

    #[test]
    fn has_project_config_risks_detects_inline_dotted_keys() {
        let ws = TempDir::new("inline-dotted");

        fs::write(ws.0.join("nonius.toml"), "hooks.pre_tool = \"echo hi\"\n").unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(ws.0.join("nonius.toml"), "custom_tools.tools = []\n").unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(
            ws.0.join("nonius.toml"),
            "mcp.servers.foo = { command = \"x\" }\n",
        )
        .unwrap();
        assert!(has_project_config_risks(&ws.0));

        fs::write(
            ws.0.join("nonius.toml"),
            "description = \"mcp.servers.foo = bar\"\n",
        )
        .unwrap();
        assert!(!has_project_config_risks(&ws.0));

        fs::write(ws.0.join("nonius.toml"), "# hooks.pre_tool = \"echo hi\"\n").unwrap();
        assert!(!has_project_config_risks(&ws.0));

        fs::write(ws.0.join("nonius.toml"), "default_model = \"gpt-4o\"\n").unwrap();
        assert!(!has_project_config_risks(&ws.0));
    }

    #[test]
    fn should_prompt_respects_trust_store_and_env() {
        let data_home = TempDir::new("home");
        let ws = TempDir::new("ws");
        fs::write(ws.0.join("nonius.toml"), "[hooks]\npre = \"echo hi\"\n").unwrap();

        assert!(!should_prompt_workspace_trust_with_env(None, &ws.0, None));
        assert!(should_prompt_workspace_trust_with_env(
            Some(&data_home.0),
            &ws.0,
            None
        ));
        assert!(!should_prompt_workspace_trust_with_env(
            Some(&data_home.0),
            &ws.0,
            Some("1")
        ));
        assert!(!should_prompt_workspace_trust_with_env(
            Some(&data_home.0),
            &ws.0,
            Some("true")
        ));

        nonius_core::trust_workspace(&data_home.0, &ws.0).unwrap();
        assert!(!should_prompt_workspace_trust_with_env(
            Some(&data_home.0),
            &ws.0,
            None
        ));
    }
}
