//! Plugin manifest parsing and validation.

use std::path::{Path, PathBuf};

use nonius_config::HookEvent;
use nonius_protocol::{NoniusError, Result};
use serde::{Deserialize, Serialize};

/// A hook declared by a plugin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookSpec {
    /// One of `session_start`, `before_tool`, `after_tool`, `on_message`.
    pub event: String,
    /// Shell command receiving the hook payload as JSON on stdin.
    pub command: String,
    /// Tool glob or `|`-separated patterns; only applies to tool events.
    #[serde(default, rename = "match")]
    pub matcher: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_hook_timeout")]
    pub timeout_ms: u64,
}

fn default_true() -> bool {
    true
}

fn default_hook_timeout() -> u64 {
    10_000
}

/// A plugin bundle manifest (`plugin.json` or `.nonius-plugin/plugin.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Directory containing `SKILL.md` files, relative to the plugin root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<PathBuf>,
    /// MCP configuration file, relative to the plugin root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<PathBuf>,
    /// Directory containing command Markdown files, relative to the plugin root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<PathBuf>,
    #[serde(default)]
    pub hooks: Vec<HookSpec>,
}

impl PluginManifest {
    /// Read and parse a manifest file.
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|source| {
            NoniusError::Config(format!(
                "could not read plugin manifest {}: {source}",
                path.display()
            ))
        })?;
        Self::parse(&text).map_err(|error| {
            NoniusError::Config(format!(
                "invalid plugin manifest {}: {error}",
                path.display()
            ))
        })
    }

    /// Parse and validate manifest JSON.
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|source| NoniusError::Config(format!("invalid plugin manifest: {source}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validate names, versions, and hook events.
    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            return Err(NoniusError::Config("plugin name must not be empty".into()));
        }
        if self.name == "."
            || self.name == ".."
            || self.name.contains('/')
            || self.name.contains('\\')
        {
            return Err(NoniusError::Config(format!(
                "invalid plugin name '{}'; use letters, digits, '.', '_' or '-'",
                self.name
            )));
        }
        if self.version.is_empty() || self.version.chars().any(char::is_whitespace) {
            return Err(NoniusError::Config(format!(
                "invalid plugin version '{}'; expected a non-empty semver-like string",
                self.version
            )));
        }
        for hook in &self.hooks {
            if HookEvent::parse(&hook.event).is_none() {
                return Err(NoniusError::Config(format!(
                    "plugin '{}' has an unknown hook event '{}'",
                    self.name, hook.event
                )));
            }
            if hook.command.trim().is_empty() {
                return Err(NoniusError::Config(format!(
                    "plugin '{}' has an empty command for event '{}'",
                    self.name, hook.event
                )));
            }
        }
        Ok(())
    }
}

impl std::str::FromStr for PluginManifest {
    type Err = NoniusError;

    fn from_str(text: &str) -> Result<Self> {
        Self::parse(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_minimal_manifest() {
        let manifest = PluginManifest::parse(
            r#"{"name":"demo","version":"1.2.3","skills":"skills/","hooks":[
                {"event":"before_tool","command":"check.sh","match":"write"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(manifest.name, "demo");
        assert_eq!(manifest.version, "1.2.3");
        assert_eq!(manifest.skills.as_deref(), Some(Path::new("skills/")));
        assert_eq!(manifest.hooks.len(), 1);
        assert_eq!(manifest.hooks[0].matcher.as_deref(), Some("write"));
        assert_eq!(manifest.hooks[0].timeout_ms, 10_000);
    }

    #[test]
    fn rejects_unknown_hooks_and_bad_names() {
        assert!(PluginManifest::parse(
            r#"{"name":"demo","version":"1.0.0","hooks":[{"event":"nope","command":"x"}]}"#
        )
        .is_err());
        assert!(PluginManifest::parse(r#"{"name":"../evil","version":"1.0.0"}"#).is_err());
        assert!(PluginManifest::parse(r#"{"name":"demo","version":""}"#).is_err());
    }
}
