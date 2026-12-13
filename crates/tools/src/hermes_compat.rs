//! Compat aliases for Hermes tool names backed by Loom-native tools.

use crate::{registry::ToolRegistry, Tool, ToolContext, ToolDefinition, ToolOutput};
use async_trait::async_trait;
use loom_protocol::{LoomError, Result};
use serde_json::Value;
use std::sync::Arc;

const ALIASES: &[(&str, &str, &str)] = &[
    (
        "read_file",
        "read",
        "Read a file using Loom's guarded reader. External files require approval.",
    ),
    (
        "write_file",
        "write",
        "Write a workspace file using Loom's approval flow.",
    ),
    (
        "patch",
        "apply_patch",
        "Patch workspace files using Loom's approval flow.",
    ),
    (
        "search_files",
        "grep",
        "Search workspace files with Loom's bounded search tool.",
    ),
    (
        "execute_code",
        "shell",
        "Run a command through Loom's permission and sandbox checks.",
    ),
    (
        "terminal",
        "shell",
        "Run a command through Loom's permission and sandbox checks.",
    ),
    (
        "clarify",
        "ask_question",
        "Ask the user through Loom's interactive question picker.",
    ),
    (
        "skills_list",
        "skill",
        "Discover and load skills through Loom's skill tool.",
    ),
    (
        "skill_view",
        "skill",
        "Discover and load skills through Loom's skill tool.",
    ),
    ("todo_list", "todo", "Manage the current turn's todo list."),
    (
        "web_extract",
        "web_fetch",
        "Fetch a web page through Loom's SSRF-checked web tool.",
    ),
];

struct AliasTool {
    name: &'static str,
    description: &'static str,
    inner: Arc<dyn Tool>,
    schema: Value,
}

#[async_trait]
impl Tool for AliasTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.into(),
            description: self.description.into(),
            input_schema: self.schema.clone(),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        self.inner
            .execute(arguments, context)
            .await
            .map_err(|error| match error {
                LoomError::Tool { message, .. } => LoomError::Tool {
                    name: self.name.into(),
                    message,
                },
                error => error,
            })
    }
}

/// Register supported Hermes names where Loom already has a native equivalent.
pub fn register_available(registry: &mut ToolRegistry) -> Result<Vec<String>> {
    let mut registered = Vec::new();
    for (name, target, description) in ALIASES {
        let Some(inner) = registry.get(target) else {
            continue;
        };
        let schema = inner.definition().input_schema;
        registry.register(AliasTool {
            name,
            description,
            inner,
            schema,
        })?;
        registered.push((*name).to_owned());
    }
    Ok(registered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        registry::ToolRegistry,
        test_support::{context, TempDir},
    };
    use serde_json::json;
    use std::fs;

    #[tokio::test]
    async fn aliases_are_discoverable_and_call_guarded_native_tools() {
        let mut registry = ToolRegistry::with_defaults().unwrap();
        let aliases = register_available(&mut registry).unwrap();
        assert_eq!(aliases.len(), 7);
        assert!(registry.get("execute_code").is_some());

        let temp = TempDir::new();
        fs::write(temp.path().join("note.txt"), "native tool").unwrap();
        let output = registry
            .execute(
                "read_file",
                json!({"path": "note.txt"}),
                &context(temp.path()),
            )
            .await
            .unwrap();
        assert_eq!(output.text, "native tool");
    }
}
