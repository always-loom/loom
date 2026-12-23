//! Parse workspace YAML, TOML, and JSON configuration files.

use crate::{
    bounded_output, parse_arguments, read_text_file, resolve_existing_path, tool_error, Tool,
    ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

const NAME: &str = "read_config";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    file_path: String,
    #[serde(default)]
    section: Option<String>,
}

pub struct ReadConfigTool;

#[async_trait]
impl Tool for ReadConfigTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Parse a workspace YAML, TOML, or JSON config file, optionally selecting a dotted key path.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": {"type": "string"},
                    "section": {"type": "string", "description": "Optional dotted key path, such as server.http."}
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> nonius_protocol::Result<ToolOutput> {
        let arguments: Arguments = parse_arguments(NAME, arguments)?;
        let path = resolve_existing_path(context, &arguments.file_path, NAME).await?;
        let text = read_text_file(context, &path, NAME).await?;
        let value = parse_config(&path, &text)?;
        let selected = match arguments
            .section
            .as_deref()
            .map(str::trim)
            .filter(|section| !section.is_empty())
        {
            Some(section) => select_section(value, section)?,
            None => value,
        };
        let output = serde_json::to_string_pretty(&selected)
            .map_err(|error| tool_error(NAME, format!("failed to format config: {error}")))?;
        Ok(bounded_output(output, context.max_output_bytes()))
    }
}

fn parse_config(path: &Path, text: &str) -> nonius_protocol::Result<Value> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "yaml" | "yml" => {
            let value: serde_yaml_rust2::Value = serde_yaml_rust2::from_str(text)
                .map_err(|error| tool_error(NAME, format!("invalid YAML: {error}")))?;
            serde_json::to_value(value)
                .map_err(|error| tool_error(NAME, format!("unsupported YAML value: {error}")))
        }
        "toml" => {
            let value: toml::Value = toml::from_str(text)
                .map_err(|error| tool_error(NAME, format!("invalid TOML: {error}")))?;
            serde_json::to_value(value)
                .map_err(|error| tool_error(NAME, format!("unsupported TOML value: {error}")))
        }
        "json" => serde_json::from_str(text)
            .map_err(|error| tool_error(NAME, format!("invalid JSON: {error}"))),
        _ => Err(tool_error(
            NAME,
            "supported config extensions are .yaml, .yml, .toml, and .json",
        )),
    }
}

fn select_section(mut value: Value, section: &str) -> nonius_protocol::Result<Value> {
    for key in section.split('.') {
        if key.is_empty() {
            return Err(tool_error(NAME, "section path contains an empty key"));
        }
        value = value
            .get(key)
            .cloned()
            .ok_or_else(|| tool_error(NAME, format!("config section '{section}' was not found")))?;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;

    #[tokio::test]
    async fn parses_yaml_toml_and_json_with_optional_section() {
        let temp = TempDir::new();
        std::fs::write(temp.path().join("app.yaml"), "server:\n  port: 8080\n").unwrap();
        std::fs::write(temp.path().join("app.toml"), "[server]\nport = 8081\n").unwrap();
        std::fs::write(temp.path().join("app.json"), r#"{"server":{"port":8082}}"#).unwrap();
        let context = context(temp.path());

        for (file_path, port) in [("app.yaml", 8080), ("app.toml", 8081), ("app.json", 8082)] {
            let output = ReadConfigTool
                .execute(json!({"file_path":file_path,"section":"server"}), &context)
                .await
                .unwrap();
            let value: Value = serde_json::from_str(&output.text).unwrap();
            assert_eq!(value["port"], port);
        }
    }

    #[tokio::test]
    async fn rejects_invalid_config_and_missing_sections() {
        let temp = TempDir::new();
        std::fs::write(temp.path().join("bad.yaml"), "a: [\n").unwrap();
        std::fs::write(temp.path().join("good.json"), "{}\n").unwrap();
        let context = context(temp.path());

        assert!(ReadConfigTool
            .execute(json!({"file_path":"bad.yaml"}), &context)
            .await
            .is_err());
        assert!(ReadConfigTool
            .execute(
                json!({"file_path":"good.json","section":"missing"}),
                &context
            )
            .await
            .is_err());
    }
}
