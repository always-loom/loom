//! Compat aliases for Hermes tool names backed by Nonius-native tools.

use crate::{registry::ToolRegistry, Tool, ToolContext, ToolDefinition, ToolOutput};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
use serde_json::Value;
use std::sync::Arc;

const ALIASES: &[(&str, &str, &str)] = &[
    (
        "read_file",
        "read",
        "Read a file using Nonius's guarded reader. External files require approval.",
    ),
    (
        "write_file",
        "write",
        "Write a workspace file using Nonius's approval flow.",
    ),
    (
        "patch",
        "apply_patch",
        "Patch workspace files using Nonius's approval flow.",
    ),
    (
        "search_files",
        "grep",
        "Search workspace files with Nonius's bounded search tool.",
    ),
    (
        "execute_code",
        "shell",
        "Run a command through Nonius's permission and sandbox checks.",
    ),
    (
        "terminal",
        "shell",
        "Run a command through Nonius's permission and sandbox checks.",
    ),
    (
        "process_manage",
        "terminal_session",
        "Manage sessions created by terminal_session through Nonius's approval and sandbox checks.",
    ),
    (
        "clarify",
        "ask_question",
        "Ask the user through Nonius's interactive question picker.",
    ),
    (
        "skills_list",
        "skill",
        "Discover and load skills through Nonius's skill tool.",
    ),
    (
        "skill_view",
        "skill",
        "Discover and load skills through Nonius's skill tool.",
    ),
    ("todo_list", "todo", "Manage the current turn's todo list."),
    (
        "web_extract",
        "web_fetch",
        "Fetch a web page through Nonius's SSRF-checked web tool.",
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
        let input_schema = if self.name == "process_manage" {
            serde_json::json!({
                "type":"object",
                "properties": {
                    "action":{"type":"string","enum":["list","poll","log","wait","kill","write"]},
                    "session_id":{"type":"string"},
                    "data":{"type":"string"},
                    "timeout_ms":{"type":"integer","minimum":1,"maximum":300000}
                },
                "required":["action"],"additionalProperties":false
            })
        } else {
            self.schema.clone()
        };
        ToolDefinition {
            name: self.name.into(),
            description: self.description.into(),
            input_schema,
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments = if self.name == "process_manage" {
            normalize_process_manage_arguments(arguments)?
        } else {
            arguments
        };
        self.inner
            .execute(arguments, context)
            .await
            .map_err(|error| match error {
                NoniusError::Tool { message, .. } => NoniusError::Tool {
                    name: self.name.into(),
                    message,
                },
                error => error,
            })
    }
}

fn normalize_process_manage_arguments(mut arguments: Value) -> Result<Value> {
    let object = arguments.as_object_mut().ok_or_else(|| NoniusError::Tool {
        name: "process_manage".into(),
        message: "arguments must be an object".into(),
    })?;
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| NoniusError::Tool {
            name: "process_manage".into(),
            message: "action must be a string".into(),
        })?;
    match action.as_str() {
        "poll" | "log" => {
            *object.get_mut("action").ok_or_else(|| NoniusError::Tool {
                name: "process_manage".into(),
                message: "action is required".into(),
            })? = Value::String("read".into())
        }
        "kill" => {
            *object.get_mut("action").ok_or_else(|| NoniusError::Tool {
                name: "process_manage".into(),
                message: "action is required".into(),
            })? = Value::String("stop".into())
        }
        "write" => {
            let data = object.remove("data").ok_or_else(|| NoniusError::Tool {
                name: "process_manage".into(),
                message: "write requires data".into(),
            })?;
            object.insert("input".into(), data);
        }
        "list" | "wait" => {}
        _ => {
            return Err(NoniusError::Tool {
                name: "process_manage".into(),
                message: "action must be list, poll, log, wait, kill, or write".into(),
            });
        }
    }
    Ok(arguments)
}

/// Register supported Hermes names where Nonius already has a native equivalent.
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
        assert_eq!(aliases.len(), 8);
        assert!(registry.get("execute_code").is_some());
        assert_eq!(
            registry
                .get("process_manage")
                .unwrap()
                .definition()
                .input_schema["properties"]["action"]["enum"],
            serde_json::json!(["list", "poll", "log", "wait", "kill", "write"])
        );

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
        let output = registry
            .execute(
                "process_manage",
                json!({"action":"list"}),
                &context(temp.path()),
            )
            .await
            .unwrap();
        assert_eq!(output.text, "No terminal sessions.");
    }

    #[test]
    fn process_manage_actions_map_to_terminal_session_actions() {
        for (input, expected) in [
            (
                json!({"action":"poll","session_id":"ts-1"}),
                json!({"action":"read","session_id":"ts-1"}),
            ),
            (
                json!({"action":"log","session_id":"ts-1"}),
                json!({"action":"read","session_id":"ts-1"}),
            ),
            (
                json!({"action":"kill","session_id":"ts-1"}),
                json!({"action":"stop","session_id":"ts-1"}),
            ),
            (
                json!({"action":"write","session_id":"ts-1","data":"yes\n"}),
                json!({"action":"write","session_id":"ts-1","input":"yes\n"}),
            ),
            (
                json!({"action":"wait","session_id":"ts-1","timeout_ms":1000}),
                json!({"action":"wait","session_id":"ts-1","timeout_ms":1000}),
            ),
        ] {
            assert_eq!(normalize_process_manage_arguments(input).unwrap(), expected);
        }
    }
}
