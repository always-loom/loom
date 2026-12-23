#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeymapPreset {
    #[default]
    Default,
    Vim,
}

impl KeymapPreset {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "vim" => Some(Self::Vim),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Vim => "vim",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyBindingMap {
    pub preset: KeymapPreset,
    pub bindings: BTreeMap<String, String>,
}

pub fn preset_bindings(preset: KeymapPreset) -> KeyBindingMap {
    let entries: &[(&str, &str)] = match preset {
        KeymapPreset::Default => &[
            ("scroll_up", "Up"),
            ("scroll_down", "Down"),
            ("scroll_page_up", "PageUp"),
            ("scroll_page_down", "PageDown"),
            ("search", "Ctrl+F"),
            ("palette", "Ctrl+P"),
            ("submit", "Enter"),
            ("quit", "Ctrl+Q"),
        ],
        KeymapPreset::Vim => &[
            ("scroll_up", "k"),
            ("scroll_down", "j"),
            ("scroll_page_up", "Ctrl+U"),
            ("scroll_page_down", "Ctrl+D"),
            ("search", "/"),
            ("palette", "Ctrl+P"),
            ("submit", "Enter"),
            ("quit", "q"),
        ],
    };

    let bindings = entries
        .iter()
        .map(|(action, key)| ((*action).to_string(), (*key).to_string()))
        .collect();

    KeyBindingMap { preset, bindings }
}

pub fn detect_binding_conflicts(map: &KeyBindingMap) -> Vec<String> {
    let mut by_key: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (action, key) in &map.bindings {
        let normalized = key.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            continue;
        }
        by_key.entry(normalized).or_default().push(action.as_str());
    }

    let mut warnings = Vec::new();
    for (key, actions) in by_key {
        if actions.len() > 1 {
            warnings.push(format!(
                "conflicting key combo '{}' bound to actions: {}",
                key,
                actions.join(", ")
            ));
        }
    }
    warnings
}

pub fn load_keybindings_with_override(path: &Path) -> (KeyBindingMap, Vec<String>) {
    let content = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return (preset_bindings(KeymapPreset::Default), Vec::new());
        }
        Err(err) => {
            return (
                preset_bindings(KeymapPreset::Default),
                vec![format!(
                    "failed to read keybindings file '{}': {err}",
                    path.display()
                )],
            );
        }
    };

    let mut preset = KeymapPreset::Default;
    let mut overrides: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once('=') else {
            warnings.push(format!("line {line_no}: expected 'key = \"value\"'"));
            continue;
        };

        let key = raw_key.trim();
        let val = raw_val.trim();
        if key.is_empty() {
            warnings.push(format!("line {line_no}: empty key"));
            continue;
        }

        let Some(unquoted) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            warnings.push(format!(
                "line {line_no}: value for '{key}' must be a quoted string"
            ));
            continue;
        };

        if key == "preset" {
            match KeymapPreset::from_name(unquoted) {
                Some(p) => preset = p,
                None => warnings.push(format!(
                    "line {line_no}: unknown preset '{unquoted}', falling back to '{}'",
                    preset.name()
                )),
            }
        } else {
            overrides.push((key.to_string(), unquoted.to_string()));
        }
    }

    let mut map = preset_bindings(preset);
    for (action, key_combo) in overrides {
        if key_combo.trim().is_empty() {
            warnings.push(format!("empty key combo for action '{action}', ignored"));
            continue;
        }
        map.bindings.insert(action, key_combo);
    }

    warnings.extend(detect_binding_conflicts(&map));
    (map, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("nonius_keybindings_{tag}_{nanos}.toml"))
    }

    #[test]
    fn loads_default_and_vim_presets() {
        let default_map = preset_bindings(KeymapPreset::Default);
        assert_eq!(default_map.preset, KeymapPreset::Default);
        assert_eq!(default_map.preset.name(), "default");
        assert_eq!(
            KeymapPreset::from_name("DEFAULT"),
            Some(KeymapPreset::Default)
        );
        assert_eq!(
            default_map.bindings.get("scroll_down").map(String::as_str),
            Some("Down")
        );
        assert_eq!(
            default_map.bindings.get("search").map(String::as_str),
            Some("Ctrl+F")
        );
        assert_eq!(
            default_map.bindings.get("palette").map(String::as_str),
            Some("Ctrl+P")
        );
        assert_eq!(
            default_map.bindings.get("submit").map(String::as_str),
            Some("Enter")
        );
        assert_eq!(
            default_map.bindings.get("quit").map(String::as_str),
            Some("Ctrl+Q")
        );
        assert!(detect_binding_conflicts(&default_map).is_empty());

        let vim_map = preset_bindings(KeymapPreset::Vim);
        assert_eq!(vim_map.preset, KeymapPreset::Vim);
        assert_eq!(vim_map.preset.name(), "vim");
        assert_eq!(KeymapPreset::from_name("vim"), Some(KeymapPreset::Vim));
        assert_eq!(KeymapPreset::from_name("emacs"), None);
        assert_eq!(
            vim_map.bindings.get("scroll_up").map(String::as_str),
            Some("k")
        );
        assert_eq!(
            vim_map.bindings.get("scroll_down").map(String::as_str),
            Some("j")
        );
        assert_eq!(
            vim_map.bindings.get("search").map(String::as_str),
            Some("/")
        );
        assert_eq!(vim_map.bindings.get("quit").map(String::as_str), Some("q"));
        assert!(detect_binding_conflicts(&vim_map).is_empty());
    }

    #[test]
    fn detects_conflicting_key_combos() {
        let mut map = preset_bindings(KeymapPreset::Default);
        map.bindings
            .insert("quit".to_string(), "ctrl+p".to_string());

        let conflicts = detect_binding_conflicts(&map);
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0].contains("ctrl+p"));
        assert!(conflicts[0].contains("palette"));
        assert!(conflicts[0].contains("quit"));
    }

    #[test]
    fn load_override_handles_missing_and_invalid_file() {
        let missing = temp_path("missing");
        let (map, warnings) = load_keybindings_with_override(&missing);
        assert_eq!(map, preset_bindings(KeymapPreset::Default));
        assert!(warnings.is_empty());

        let invalid = temp_path("invalid");
        fs::write(
            &invalid,
            "preset = \"vim\"\n\
             broken_line\n\
             scroll_up = k_unquoted\n\
             quit = \"Ctrl+P\"\n",
        )
        .expect("write temp keybindings file");

        let (map, warnings) = load_keybindings_with_override(&invalid);
        let _ = fs::remove_file(&invalid);

        assert_eq!(map.preset, KeymapPreset::Vim);
        assert_eq!(map.bindings.get("quit").map(String::as_str), Some("Ctrl+P"));
        assert!(warnings.len() >= 3);
        assert!(warnings.iter().any(|w| w.contains("line 2")));
        assert!(warnings.iter().any(|w| w.contains("line 3")));
        assert!(warnings.iter().any(|w| w.contains("conflicting key combo")));
    }
}
