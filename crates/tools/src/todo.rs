//! In-memory task list scoped to one agent session.
use crate::{
    bounded_output, ensure_not_cancelled, parse_arguments, tool_error, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_protocol::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const NAME: &str = "todo";

#[derive(Clone, Default)]
pub struct TodoList(Arc<Mutex<Vec<Item>>>);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    text: String,
    done: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    items: Option<Vec<Item>>,
}

pub struct TodoTool;

#[async_trait]
impl Tool for TodoTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Read the session task list, or replace it by supplying all items.".into(),
            input_schema: json!({
                "type":"object", "additionalProperties":false,
                "properties":{"items":{"type":"array","maxItems":32,"items":{
                    "type":"object","properties":{"text":{"type":"string","maxLength":256},"done":{"type":"boolean"}},
                    "required":["text","done"],"additionalProperties":false
                }}}
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let args: Arguments = parse_arguments(NAME, arguments)?;
        ensure_not_cancelled(context)?;
        let mut stored = context
            .todos
            .0
            .lock()
            .map_err(|_| tool_error(NAME, "task list is unavailable"))?;
        if let Some(items) = args.items {
            if items.len() > 32
                || items.iter().any(|item| {
                    item.text.trim().is_empty()
                        || item.text.chars().count() > 256
                        || item.text.contains(char::is_control)
                })
            {
                return Err(tool_error(
                    NAME,
                    "provide up to 32 tasks with at most 256 characters of single-line text each",
                ));
            }
            *stored = items;
        }
        let result = serde_json::to_string(&*stored)
            .map_err(|_| tool_error(NAME, "failed to encode the task list"))?;
        Ok(bounded_output(result, context.max_output_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retains_items_within_the_same_list_only() {
        let root = std::env::current_dir().unwrap();
        let context = ToolContext::new(root.clone(), Default::default()).unwrap();
        TodoTool
            .execute(
                json!({"items":[{"text":"Test the feature","done":false}]}),
                &context,
            )
            .await
            .unwrap();
        let same = TodoTool.execute(json!({}), &context.clone()).await.unwrap();
        assert!(same.text.contains("Test the feature"));
        let other = ToolContext::new(root, Default::default()).unwrap();
        assert_eq!(
            TodoTool.execute(json!({}), &other).await.unwrap().text,
            "[]"
        );
    }
}
