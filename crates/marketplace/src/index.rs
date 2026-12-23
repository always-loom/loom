//! Reading `marketplace.json` indexes.

use std::fs;
use std::path::Path;

use nonius_protocol::{NoniusError, Result};
use serde::{Deserialize, Deserializer, Serialize};

/// One plugin advertised by a marketplace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplacePlugin {
    #[serde(default)]
    pub name: String,
    pub version: String,
    pub source: String,
    #[serde(default)]
    pub description: String,
}

/// A marketplace index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceIndex {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_origin: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(
        default,
        deserialize_with = "deserialize_plugins",
        serialize_with = "serialize_plugins"
    )]
    pub plugins: Vec<MarketplacePlugin>,
}

fn deserialize_plugins<'de, D>(
    deserializer: D,
) -> std::result::Result<Vec<MarketplacePlugin>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|item| serde_json::from_value(item).map_err(serde::de::Error::custom))
            .collect(),
        serde_json::Value::Object(entries) => entries
            .into_iter()
            .map(|(name, item)| {
                let mut plugin: MarketplacePlugin =
                    serde_json::from_value(item).map_err(serde::de::Error::custom)?;
                if plugin.name.is_empty() {
                    plugin.name = name;
                }
                Ok(plugin)
            })
            .collect(),
        _ => Err(serde::de::Error::custom(
            "plugins must be an array or an object keyed by name",
        )),
    }
}

fn serialize_plugins<S>(
    plugins: &[MarketplacePlugin],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serde::Serialize::serialize(plugins, serializer)
}

impl std::str::FromStr for MarketplaceIndex {
    type Err = NoniusError;

    fn from_str(text: &str) -> Result<Self> {
        Self::parse(text)
    }
}

impl MarketplaceIndex {
    /// Read and parse a marketplace index.
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|source| {
            NoniusError::Config(format!("could not read {}: {source}", path.display()))
        })?;
        Self::parse(&text).map_err(|error| {
            NoniusError::Config(format!("invalid marketplace {}: {error}", path.display()))
        })
    }

    /// Parse marketplace JSON. Both an array of plugins and an object keyed by name are accepted.
    pub fn parse(text: &str) -> Result<Self> {
        serde_json::from_str(text)
            .map_err(|source| NoniusError::Config(format!("invalid marketplace: {source}")))
    }

    /// Look up a plugin by exact name.
    pub fn get(&self, name: &str) -> Option<&MarketplacePlugin> {
        self.plugins.iter().find(|plugin| plugin.name == name)
    }

    /// Search names and descriptions case-insensitively.
    pub fn search(&self, query: &str) -> Vec<&MarketplacePlugin> {
        let query = query.to_lowercase();
        self.plugins
            .iter()
            .filter(|plugin| {
                plugin.name.to_lowercase().contains(&query)
                    || plugin.description.to_lowercase().contains(&query)
            })
            .collect()
    }

    /// Names in deterministic order.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .plugins
            .iter()
            .map(|plugin| plugin.name.as_str())
            .collect();
        names.sort_unstable();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_array_of_plugins() {
        let index = MarketplaceIndex::parse(
            r#"{"name":"demo","plugins":[{"name":"a","version":"1.0.0","source":"npx:a"}]}"#,
        )
        .unwrap();
        assert_eq!(index.name, "demo");
        assert_eq!(index.get("a").unwrap().version, "1.0.0");
        assert_eq!(index.names(), vec!["a"]);
    }

    #[test]
    fn parses_a_map_keyed_by_name() {
        let index = MarketplaceIndex::parse(
            r#"{"name":"demo","plugins":{"b":{"version":"2.0.0","source":"path:/b"}}}"#,
        )
        .unwrap();
        assert_eq!(index.get("b").unwrap().version, "2.0.0");
        assert_eq!(index.names(), vec!["b"]);
    }

    #[test]
    fn searches_names_and_descriptions() {
        let index = MarketplaceIndex::parse(
            r#"{"name":"demo","plugins":[
                {"name":"linter","version":"1.0.0","source":"npx:lint","description":"Fast linter"},
                {"name":"formatter","version":"1.0.0","source":"npx:fmt","description":"Code formatter"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(index.search("LINT").len(), 1);
        assert_eq!(index.search("formatter").len(), 1);
        assert!(index.search("missing").is_empty());
    }
}
