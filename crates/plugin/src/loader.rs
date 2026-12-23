//! Loading a plugin bundle: manifest, skills, commands, MCP servers, and hooks.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use nonius_config::McpServerConfig;
use nonius_protocol::{NoniusError, Result};
use nonius_skills::{SkillIndex, SkillRoot};
use serde::Deserialize;

use crate::manifest::PluginManifest;

/// A loaded plugin bundle.
#[derive(Debug, Clone)]
pub struct Plugin {
    pub manifest: PluginManifest,
    root: PathBuf,
    skills_dir: Option<PathBuf>,
    commands_dir: Option<PathBuf>,
    mcp_servers: BTreeMap<String, McpServerConfig>,
}

impl Plugin {
    /// Load the plugin at `root`, accepting either `plugin.json` or `.nonius-plugin/plugin.json`.
    pub fn load(root: impl AsRef<Path>) -> Result<Self> {
        let root = std::fs::canonicalize(root.as_ref()).map_err(|source| {
            NoniusError::Config(format!(
                "could not open plugin directory {}: {source}",
                root.as_ref().display()
            ))
        })?;
        let manifest_path = if root.join("plugin.json").is_file() {
            root.join("plugin.json")
        } else if root.join(".nonius-plugin/plugin.json").is_file() {
            root.join(".nonius-plugin/plugin.json")
        } else {
            return Err(NoniusError::Config(format!(
                "no plugin.json found in {}",
                root.display()
            )));
        };
        let manifest = PluginManifest::read(&manifest_path)?;
        let skills_dir = match manifest.skills.as_deref() {
            Some(relative) => Some(resolve_asset(&root, relative)?),
            None if root.join("skills").is_dir() => Some(root.join("skills")),
            None => None,
        };
        let commands_dir = match manifest.commands.as_deref() {
            Some(relative) => Some(resolve_asset(&root, relative)?),
            None if root.join("commands").is_dir() => Some(root.join("commands")),
            None => None,
        };
        let mcp_path = match manifest.mcp.as_deref() {
            Some(relative) => Some(resolve_asset(&root, relative)?),
            None if root.join(".mcp.json").is_file() => Some(root.join(".mcp.json")),
            None => None,
        };
        let mcp_servers = match mcp_path {
            Some(path) => parse_mcp_config(&fs::read_to_string(&path).map_err(|source| {
                NoniusError::Config(format!("could not read {}: {source}", path.display()))
            })?)?,
            None => BTreeMap::new(),
        };

        Ok(Self {
            manifest,
            root,
            skills_dir,
            commands_dir,
            mcp_servers,
        })
    }

    /// Load every immediate subdirectory of `dir` that contains a manifest.
    pub fn load_all(dir: impl AsRef<Path>) -> Result<Vec<Self>> {
        let entries = match std::fs::read_dir(dir.as_ref()) {
            Ok(entries) => entries,
            Err(source) => {
                return Err(NoniusError::Config(format!(
                    "could not read plugin directory {}: {source}",
                    dir.as_ref().display()
                )))
            }
        };
        let mut plugins = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(source) => {
                    return Err(NoniusError::Config(format!(
                        "could not read plugin entry: {source}"
                    )))
                }
            };
            let is_dir = match entry.file_type() {
                Ok(file_type) => file_type.is_dir(),
                Err(source) => {
                    return Err(NoniusError::Config(format!(
                        "could not stat plugin entry: {source}"
                    )))
                }
            };
            if !is_dir {
                continue;
            }
            if let Ok(plugin) = Self::load(entry.path()) {
                plugins.push(plugin);
            }
        }
        plugins.sort_by(|left, right| left.manifest.name.cmp(&right.manifest.name));
        Ok(plugins)
    }

    /// Root directory of the plugin.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Skills root, when the plugin declares or ships one.
    pub fn skill_root(&self) -> Option<SkillRoot> {
        self.skills_dir
            .as_ref()
            .map(|path| SkillRoot::plugin(path.clone()))
    }

    /// Slash-command root, when the plugin declares or ships commands.
    pub fn command_root(&self) -> Option<nonius_commands::CommandRoot> {
        self.commands_dir
            .as_ref()
            .map(|path| nonius_commands::CommandRoot::plugin(path.clone()))
    }

    /// MCP servers declared by the plugin.
    pub fn mcp_servers(&self) -> &BTreeMap<String, McpServerConfig> {
        &self.mcp_servers
    }

    /// Hooks declared by the plugin.
    pub fn hooks(&self) -> Vec<crate::manifest::HookSpec> {
        self.manifest.hooks.clone()
    }

    /// Index skills in this bundle. Invalid files become warnings, not load errors.
    pub fn skill_index(&self) -> Result<SkillIndex> {
        let mut roots = Vec::new();
        if let Some(root) = self.skill_root() {
            roots.push(root);
        }
        SkillIndex::load(&roots).map_err(|source| {
            NoniusError::Config(format!("could not load plugin skills: {source}"))
        })
    }
}

fn resolve_asset(root: &Path, relative: &Path) -> Result<PathBuf> {
    if relative.is_absolute() {
        return Err(NoniusError::Config(format!(
            "plugin path {} must be relative to the plugin root",
            relative.display()
        )));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => {
                current.push(part);
                let meta = fs::symlink_metadata(&current).map_err(|source| {
                    NoniusError::Config(format!(
                        "plugin asset {} does not exist or cannot be inspected: {source}",
                        current.display()
                    ))
                })?;
                if meta.file_type().is_symlink() {
                    return Err(NoniusError::Config(format!(
                        "plugin asset {} must not traverse symlinks",
                        relative.display()
                    )));
                }
            }
            std::path::Component::CurDir => {}
            _ => {
                return Err(NoniusError::Config(format!(
                    "plugin path {} must not contain '..'",
                    relative.display()
                )));
            }
        }
    }
    let canon_root = fs::canonicalize(root).map_err(|source| {
        NoniusError::Config(format!(
            "could not canonicalize plugin root {}: {source}",
            root.display()
        ))
    })?;
    let canon_target = fs::canonicalize(&current).map_err(|source| {
        NoniusError::Config(format!(
            "plugin asset {} does not exist: {source}",
            current.display()
        ))
    })?;
    if !canon_target.starts_with(&canon_root) {
        return Err(NoniusError::Config(format!(
            "plugin asset {} escapes plugin root",
            relative.display()
        )));
    }
    Ok(canon_target)
}

#[derive(Deserialize)]
struct McpFile {
    #[serde(default, rename = "mcpServers")]
    mcp_servers: BTreeMap<String, McpServerConfig>,
}

fn parse_mcp_config(text: &str) -> Result<BTreeMap<String, McpServerConfig>> {
    if let Ok(config) = serde_json::from_str::<McpFile>(text) {
        return Ok(config.mcp_servers);
    }
    serde_json::from_str::<BTreeMap<String, McpServerConfig>>(text)
        .map_err(|source| NoniusError::Config(format!("invalid MCP configuration: {source}")))
}

/// Re-exported for callers that need to name the manifest type explicitly.
pub use crate::manifest::PluginManifest as PluginManifestType;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-plugin-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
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
    fn loads_manifest_skills_commands_mcp_and_hooks() {
        let temp = TempDir::new();
        fs::create_dir_all(temp.0.join("skills/demo")).unwrap();
        fs::write(
            temp.0.join("skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: Demo skill\n---\n\nBody.\n",
        )
        .unwrap();
        fs::create_dir_all(temp.0.join("commands")).unwrap();
        fs::write(
            temp.0.join("commands/summarize.md"),
            "---\ndescription: Summarize\n---\n\nSummarize $ARGUMENTS\n",
        )
        .unwrap();
        fs::write(
            temp.0.join(".mcp.json"),
            r#"{"mcpServers":{"demo":{"command":"npx","args":["-y","demo-server"]}}}"#,
        )
        .unwrap();
        fs::write(
            temp.0.join("plugin.json"),
            r#"{"name":"demo","version":"1.0.0","skills":"skills","commands":"commands","mcp":".mcp.json","hooks":[{"event":"before_tool","command":"guard","match":"write"}]}"#,
        )
        .unwrap();

        let plugin = Plugin::load(&temp.0).unwrap();
        assert_eq!(plugin.manifest.name, "demo");
        assert_eq!(
            plugin.skill_root().unwrap().path,
            temp.0.join("skills").canonicalize().unwrap()
        );
        assert!(plugin.command_root().is_some());
        assert_eq!(plugin.mcp_servers().len(), 1);
        assert_eq!(plugin.skill_index().unwrap().available_count(), 1);
        let hooks = crate::hook_bridge::bridge(&plugin);
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].matcher.as_deref(), Some("write"));
        assert_eq!(hooks[0].timeout_ms, 10_000);
    }

    #[test]
    fn load_all_ignores_directories_without_manifests() {
        let temp = TempDir::new();
        fs::create_dir_all(temp.0.join("demo")).unwrap();
        fs::write(
            temp.0.join("demo/plugin.json"),
            r#"{"name":"demo","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::create_dir_all(temp.0.join("empty")).unwrap();
        let plugins = Plugin::load_all(&temp.0).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.name, "demo");
    }

    #[test]
    fn rejects_traversal_in_assets() {
        let temp = TempDir::new();
        fs::write(
            temp.0.join("plugin.json"),
            r#"{"name":"demo","version":"1.0.0","skills":"../skills"}"#,
        )
        .unwrap();
        assert!(Plugin::load(&temp.0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escaping_plugin_root() {
        let temp = TempDir::new();
        let outside = temp.0.join("outside");
        let plugin_dir = temp.0.join("plugin");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&plugin_dir).unwrap();
        std::os::unix::fs::symlink(&outside, plugin_dir.join("skills")).unwrap();
        fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"name":"demo","version":"1.0.0","skills":"skills"}"#,
        )
        .unwrap();
        assert!(Plugin::load(&plugin_dir).is_err());
    }
}
