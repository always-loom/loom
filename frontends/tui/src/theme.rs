//! Shared colors and styles for the terminal interface.

use std::path::Path;

use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ThemePreset {
    #[default]
    Dark,
    Light,
    Catppuccin,
    Gruvbox,
    TokyoNight,
}

#[allow(dead_code)]
impl ThemePreset {
    pub const ALL: &'static [Self] = &[
        Self::Dark,
        Self::Light,
        Self::Catppuccin,
        Self::Gruvbox,
        Self::TokyoNight,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            "catppuccin" => Some(Self::Catppuccin),
            "gruvbox" => Some(Self::Gruvbox),
            "tokyo-night" | "tokyonight" => Some(Self::TokyoNight),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Catppuccin => "catppuccin",
            Self::Gruvbox => "gruvbox",
            Self::TokyoNight => "tokyo-night",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub title: Style,
    pub border: Style,
    pub border_focused: Style,
    pub border_ready: Style,
    pub border_plan: Style,
    pub border_error: Style,
    pub badge_trusted: Style,
    pub badge_untrusted: Style,
    pub badge_mode_build: Style,
    pub badge_mode_plan: Style,
    pub muted: Style,
    pub user: Style,
    pub assistant: Style,
    pub notice: Style,
    pub error: Style,
    pub heading: Style,
    pub code: Style,
    pub path_directory: Style,
    pub path_file: Style,
    pub attachment: Style,
    pub cursor: Style,
    pub diff_add: Style,
    pub diff_remove: Style,
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_preset(ThemePreset::Dark)
    }
}

#[allow(dead_code)]
impl Theme {
    pub fn from_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::Dark => Self {
                title: Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
                border: Style::default().fg(Color::DarkGray),
                border_focused: Style::default().fg(Color::Cyan),
                border_ready: Style::default().fg(Color::Green),
                border_plan: Style::default().fg(Color::Yellow),
                border_error: Style::default().fg(Color::Red),
                badge_trusted: Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
                badge_untrusted: Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
                badge_mode_build: Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
                badge_mode_plan: Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
                muted: Style::default().fg(Color::DarkGray),
                user: Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
                assistant: Style::default().fg(Color::White),
                notice: Style::default().fg(Color::Gray),
                error: Style::default().fg(Color::Red),
                heading: Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
                code: Style::default().fg(Color::Gray),
                path_directory: Style::default().fg(Color::Green),
                path_file: Style::default()
                    .fg(Color::LightBlue)
                    .add_modifier(Modifier::UNDERLINED),
                attachment: Style::default()
                    .fg(Color::White)
                    .bg(Color::Rgb(35, 60, 95))
                    .add_modifier(Modifier::BOLD),
                cursor: Style::default().fg(Color::Cyan),
                diff_add: Style::default().fg(Color::Green),
                diff_remove: Style::default().fg(Color::Red),
            },
            ThemePreset::Light => Self {
                title: Style::default()
                    .fg(Color::Rgb(24, 24, 27))
                    .add_modifier(Modifier::BOLD),
                border: Style::default().fg(Color::Rgb(161, 161, 170)),
                border_focused: Style::default().fg(Color::Rgb(2, 132, 199)),
                border_ready: Style::default().fg(Color::Rgb(22, 163, 74)),
                border_plan: Style::default().fg(Color::Rgb(202, 138, 4)),
                border_error: Style::default().fg(Color::Rgb(220, 38, 38)),
                badge_trusted: Style::default()
                    .fg(Color::Rgb(21, 128, 61))
                    .add_modifier(Modifier::BOLD),
                badge_untrusted: Style::default()
                    .fg(Color::Rgb(180, 83, 9))
                    .add_modifier(Modifier::BOLD),
                badge_mode_build: Style::default()
                    .fg(Color::Rgb(3, 105, 161))
                    .add_modifier(Modifier::BOLD),
                badge_mode_plan: Style::default()
                    .fg(Color::Rgb(161, 98, 7))
                    .add_modifier(Modifier::BOLD),
                muted: Style::default().fg(Color::Rgb(113, 113, 122)),
                user: Style::default()
                    .fg(Color::Rgb(21, 128, 61))
                    .add_modifier(Modifier::BOLD),
                assistant: Style::default().fg(Color::Rgb(24, 24, 27)),
                notice: Style::default().fg(Color::Rgb(82, 82, 91)),
                error: Style::default().fg(Color::Rgb(185, 28, 28)),
                heading: Style::default()
                    .fg(Color::Rgb(9, 9, 11))
                    .add_modifier(Modifier::BOLD),
                code: Style::default().fg(Color::Rgb(63, 63, 70)),
                path_directory: Style::default().fg(Color::Rgb(21, 128, 61)),
                path_file: Style::default()
                    .fg(Color::Rgb(3, 105, 161))
                    .add_modifier(Modifier::UNDERLINED),
                attachment: Style::default()
                    .fg(Color::Rgb(24, 24, 27))
                    .bg(Color::Rgb(219, 234, 254))
                    .add_modifier(Modifier::BOLD),
                cursor: Style::default().fg(Color::Rgb(2, 132, 199)),
                diff_add: Style::default().fg(Color::Rgb(22, 163, 74)),
                diff_remove: Style::default().fg(Color::Rgb(220, 38, 38)),
            },
            ThemePreset::Catppuccin => Self {
                title: Style::default()
                    .fg(Color::Rgb(205, 214, 244))
                    .add_modifier(Modifier::BOLD),
                border: Style::default().fg(Color::Rgb(88, 91, 112)),
                border_focused: Style::default().fg(Color::Rgb(137, 180, 250)),
                border_ready: Style::default().fg(Color::Rgb(166, 227, 161)),
                border_plan: Style::default().fg(Color::Rgb(249, 226, 175)),
                border_error: Style::default().fg(Color::Rgb(243, 139, 168)),
                badge_trusted: Style::default()
                    .fg(Color::Rgb(166, 227, 161))
                    .add_modifier(Modifier::BOLD),
                badge_untrusted: Style::default()
                    .fg(Color::Rgb(249, 226, 175))
                    .add_modifier(Modifier::BOLD),
                badge_mode_build: Style::default()
                    .fg(Color::Rgb(137, 180, 250))
                    .add_modifier(Modifier::BOLD),
                badge_mode_plan: Style::default()
                    .fg(Color::Rgb(249, 226, 175))
                    .add_modifier(Modifier::BOLD),
                muted: Style::default().fg(Color::Rgb(108, 112, 134)),
                user: Style::default()
                    .fg(Color::Rgb(166, 227, 161))
                    .add_modifier(Modifier::BOLD),
                assistant: Style::default().fg(Color::Rgb(205, 214, 244)),
                notice: Style::default().fg(Color::Rgb(166, 173, 200)),
                error: Style::default().fg(Color::Rgb(243, 139, 168)),
                heading: Style::default()
                    .fg(Color::Rgb(203, 166, 247))
                    .add_modifier(Modifier::BOLD),
                code: Style::default().fg(Color::Rgb(148, 226, 213)),
                path_directory: Style::default().fg(Color::Rgb(166, 227, 161)),
                path_file: Style::default()
                    .fg(Color::Rgb(137, 180, 250))
                    .add_modifier(Modifier::UNDERLINED),
                attachment: Style::default()
                    .fg(Color::Rgb(205, 214, 244))
                    .bg(Color::Rgb(49, 50, 68))
                    .add_modifier(Modifier::BOLD),
                cursor: Style::default().fg(Color::Rgb(245, 224, 220)),
                diff_add: Style::default().fg(Color::Rgb(166, 227, 161)),
                diff_remove: Style::default().fg(Color::Rgb(243, 139, 168)),
            },
            ThemePreset::Gruvbox => Self {
                title: Style::default()
                    .fg(Color::Rgb(235, 219, 178))
                    .add_modifier(Modifier::BOLD),
                border: Style::default().fg(Color::Rgb(102, 92, 84)),
                border_focused: Style::default().fg(Color::Rgb(250, 189, 47)),
                border_ready: Style::default().fg(Color::Rgb(184, 187, 38)),
                border_plan: Style::default().fg(Color::Rgb(254, 128, 25)),
                border_error: Style::default().fg(Color::Rgb(251, 73, 52)),
                badge_trusted: Style::default()
                    .fg(Color::Rgb(184, 187, 38))
                    .add_modifier(Modifier::BOLD),
                badge_untrusted: Style::default()
                    .fg(Color::Rgb(254, 128, 25))
                    .add_modifier(Modifier::BOLD),
                badge_mode_build: Style::default()
                    .fg(Color::Rgb(131, 165, 152))
                    .add_modifier(Modifier::BOLD),
                badge_mode_plan: Style::default()
                    .fg(Color::Rgb(250, 189, 47))
                    .add_modifier(Modifier::BOLD),
                muted: Style::default().fg(Color::Rgb(146, 131, 116)),
                user: Style::default()
                    .fg(Color::Rgb(184, 187, 38))
                    .add_modifier(Modifier::BOLD),
                assistant: Style::default().fg(Color::Rgb(235, 219, 178)),
                notice: Style::default().fg(Color::Rgb(168, 153, 132)),
                error: Style::default().fg(Color::Rgb(251, 73, 52)),
                heading: Style::default()
                    .fg(Color::Rgb(250, 189, 47))
                    .add_modifier(Modifier::BOLD),
                code: Style::default().fg(Color::Rgb(142, 192, 124)),
                path_directory: Style::default().fg(Color::Rgb(184, 187, 38)),
                path_file: Style::default()
                    .fg(Color::Rgb(131, 165, 152))
                    .add_modifier(Modifier::UNDERLINED),
                attachment: Style::default()
                    .fg(Color::Rgb(235, 219, 178))
                    .bg(Color::Rgb(60, 56, 54))
                    .add_modifier(Modifier::BOLD),
                cursor: Style::default().fg(Color::Rgb(250, 189, 47)),
                diff_add: Style::default().fg(Color::Rgb(184, 187, 38)),
                diff_remove: Style::default().fg(Color::Rgb(251, 73, 52)),
            },
            ThemePreset::TokyoNight => Self {
                title: Style::default()
                    .fg(Color::Rgb(192, 202, 245))
                    .add_modifier(Modifier::BOLD),
                border: Style::default().fg(Color::Rgb(65, 72, 104)),
                border_focused: Style::default().fg(Color::Rgb(122, 162, 247)),
                border_ready: Style::default().fg(Color::Rgb(158, 206, 106)),
                border_plan: Style::default().fg(Color::Rgb(224, 175, 104)),
                border_error: Style::default().fg(Color::Rgb(247, 118, 142)),
                badge_trusted: Style::default()
                    .fg(Color::Rgb(158, 206, 106))
                    .add_modifier(Modifier::BOLD),
                badge_untrusted: Style::default()
                    .fg(Color::Rgb(224, 175, 104))
                    .add_modifier(Modifier::BOLD),
                badge_mode_build: Style::default()
                    .fg(Color::Rgb(125, 207, 255))
                    .add_modifier(Modifier::BOLD),
                badge_mode_plan: Style::default()
                    .fg(Color::Rgb(224, 175, 104))
                    .add_modifier(Modifier::BOLD),
                muted: Style::default().fg(Color::Rgb(86, 95, 137)),
                user: Style::default()
                    .fg(Color::Rgb(158, 206, 106))
                    .add_modifier(Modifier::BOLD),
                assistant: Style::default().fg(Color::Rgb(192, 202, 245)),
                notice: Style::default().fg(Color::Rgb(169, 177, 214)),
                error: Style::default().fg(Color::Rgb(247, 118, 142)),
                heading: Style::default()
                    .fg(Color::Rgb(187, 154, 247))
                    .add_modifier(Modifier::BOLD),
                code: Style::default().fg(Color::Rgb(115, 218, 202)),
                path_directory: Style::default().fg(Color::Rgb(158, 206, 106)),
                path_file: Style::default()
                    .fg(Color::Rgb(122, 162, 247))
                    .add_modifier(Modifier::UNDERLINED),
                attachment: Style::default()
                    .fg(Color::Rgb(192, 202, 245))
                    .bg(Color::Rgb(41, 46, 66))
                    .add_modifier(Modifier::BOLD),
                cursor: Style::default().fg(Color::Rgb(125, 207, 255)),
                diff_add: Style::default().fg(Color::Rgb(158, 206, 106)),
                diff_remove: Style::default().fg(Color::Rgb(247, 118, 142)),
            },
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        ThemePreset::from_name(name).map(Self::from_preset)
    }

    pub fn load_with_override(path: &Path) -> (Self, Option<String>) {
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!("failed to read {}: {err}", path.display())),
                );
            }
        };

        let mut preset_value = None;
        for raw_line in content.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return (
                    Self::default(),
                    Some(format!("invalid line in {}: {line}", path.display())),
                );
            };
            if key.trim() == "preset" {
                let raw = value.trim();
                let unquoted = raw
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(raw);
                preset_value = Some(unquoted.trim().to_string());
            }
        }

        match preset_value {
            Some(name) => match Self::from_name(&name) {
                Some(theme) => (theme, None),
                None => (
                    Self::default(),
                    Some(format!(
                        "unknown theme preset '{name}' in {}; falling back to dark",
                        path.display()
                    )),
                ),
            },
            None => (
                Self::default(),
                Some(format!(
                    "missing 'preset' key in {}; falling back to dark",
                    path.display()
                )),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time went backwards")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nonius-theme-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn preset_from_name_parses_all_presets_case_insensitive() {
        assert_eq!(ThemePreset::from_name("dark"), Some(ThemePreset::Dark));
        assert_eq!(ThemePreset::from_name("DARK"), Some(ThemePreset::Dark));
        assert_eq!(ThemePreset::from_name("Light"), Some(ThemePreset::Light));
        assert_eq!(
            ThemePreset::from_name("CaTpPuCcIn"),
            Some(ThemePreset::Catppuccin)
        );
        assert_eq!(
            ThemePreset::from_name("gruvbox"),
            Some(ThemePreset::Gruvbox)
        );
        assert_eq!(
            ThemePreset::from_name("tokyo-night"),
            Some(ThemePreset::TokyoNight)
        );
        assert_eq!(
            ThemePreset::from_name("TokyoNight"),
            Some(ThemePreset::TokyoNight)
        );
        assert_eq!(ThemePreset::from_name("unknown"), None);
    }

    #[test]
    fn presets_have_distinct_colors() {
        let themes: Vec<Theme> = ThemePreset::ALL
            .iter()
            .copied()
            .map(Theme::from_preset)
            .collect();
        for i in 0..themes.len() {
            for j in (i + 1)..themes.len() {
                assert_ne!(
                    themes[i].border_focused.fg,
                    themes[j].border_focused.fg,
                    "presets {} and {} share border_focused color",
                    ThemePreset::ALL[i].name(),
                    ThemePreset::ALL[j].name()
                );
            }
        }
    }

    #[test]
    fn load_with_override_handles_missing_valid_and_invalid_files() {
        let dir = unique_temp_dir("override");

        let missing = dir.join("missing.toml");
        let (theme, warn) = Theme::load_with_override(&missing);
        assert!(warn.is_none());
        assert_eq!(theme.border_focused.fg, Theme::default().border_focused.fg);

        let valid = dir.join("valid.toml");
        std::fs::write(&valid, "# comment\npreset = \"gruvbox\"\n").expect("write valid");
        let (theme, warn) = Theme::load_with_override(&valid);
        assert!(warn.is_none());
        assert_eq!(
            theme.border_focused.fg,
            Theme::from_preset(ThemePreset::Gruvbox).border_focused.fg
        );

        let invalid_preset = dir.join("invalid-preset.toml");
        std::fs::write(&invalid_preset, "preset = \"solarized\"\n").expect("write invalid");
        let (theme, warn) = Theme::load_with_override(&invalid_preset);
        assert!(warn.is_some());
        assert_eq!(theme.border_focused.fg, Theme::default().border_focused.fg);

        let invalid_syntax = dir.join("invalid-syntax.toml");
        std::fs::write(&invalid_syntax, "not a key value line\n").expect("write syntax");
        let (theme, warn) = Theme::load_with_override(&invalid_syntax);
        assert!(warn.is_some());
        assert_eq!(theme.border_focused.fg, Theme::default().border_focused.fg);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
