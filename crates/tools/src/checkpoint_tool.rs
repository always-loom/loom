//! Model-facing checkpoint tool: save and list snapshots.

use crate::{parse_arguments, tool_error, Tool, ToolContext, ToolDefinition, ToolOutput};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const NAME: &str = "checkpoint";

/// Backend interface implemented by `core` with the shadow-Git store.
pub trait CheckpointApi: Send + Sync {
    fn save(&self, message: &str) -> Result<Option<CheckpointInfo>>;
    fn list(&self, limit: usize) -> Result<Vec<CheckpointInfo>>;
    fn undo(&self) -> Result<CheckpointInfo>;
    fn rewind(&self, target: &str) -> Result<CheckpointInfo>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointInfo {
    pub id: String,
    pub short_id: String,
    pub message: String,
    pub created_at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    action: Action,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Save,
    List,
    Undo,
    Rewind,
}

pub struct CheckpointTool<A: CheckpointApi> {
    api: Arc<A>,
}

impl<A: CheckpointApi + 'static> CheckpointTool<A> {
    pub fn new(api: A) -> Self {
        Self { api: Arc::new(api) }
    }

    pub fn with_shared(api: Arc<A>) -> Self {
        Self { api }
    }
}

#[async_trait]
impl<A: CheckpointApi + 'static> Tool for CheckpointTool<A> {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Save a checkpoint of the workspace or list checkpoints. Restoring a checkpoint requires an explicit user command."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["save", "list"]},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "For list: number of checkpoints (default 10)."},
                    "message": {"type": "string", "description": "For save: optional label."}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        if context.cancellation().is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let arguments: Arguments = parse_arguments(NAME, arguments)?;
        if matches!(arguments.action, Action::Undo | Action::Rewind) {
            return Err(tool_error(
                NAME,
                "restoring checkpoints is unavailable to the model; use /undo or /rewind explicitly",
            ));
        }
        let api = Arc::clone(&self.api);
        let output = tokio::task::spawn_blocking(move || execute_action(&api, &arguments))
            .await
            .map_err(|_| NoniusError::Internal("checkpoint: tool task failed".into()))??;
        Ok(output)
    }
}

fn execute_action<A: CheckpointApi>(api: &Arc<A>, arguments: &Arguments) -> Result<ToolOutput> {
    match arguments.action {
        Action::Save => {
            let message = arguments.message.as_deref().unwrap_or("checkpoint");
            match api.save(message)? {
                Some(info) => Ok(ToolOutput::new(format!(
                    "Checkpoint saved: {} ({})",
                    info.short_id, info.message
                ))),
                None => Ok(ToolOutput::new(
                    "No changes since the latest checkpoint.".to_string(),
                )),
            }
        }
        Action::List => {
            let limit = arguments.limit.unwrap_or(10).clamp(1, 100) as usize;
            let checkpoints = api.list(limit)?;
            if checkpoints.is_empty() {
                return Ok(ToolOutput::new("No checkpoints yet.".to_string()));
            }
            let lines = checkpoints
                .iter()
                .enumerate()
                .map(|(index, info)| {
                    format!(
                        "{}. {} {} — {}",
                        index + 1,
                        info.short_id,
                        describe_time(info.created_at),
                        info.message
                    )
                })
                .collect::<Vec<_>>();
            Ok(ToolOutput::new(format!(
                "{} checkpoint(s):\n{}",
                checkpoints.len(),
                lines.join("\n")
            )))
        }
        Action::Undo | Action::Rewind => Err(tool_error(
            NAME,
            "restoring checkpoints is unavailable to the model; use /undo or /rewind explicitly",
        )),
    }
}

fn describe_time(created_at: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let difference = now.saturating_sub(created_at);
    if difference < 60 {
        "just now".to_owned()
    } else if difference < 3_600 {
        format!("{} min ago", difference / 60)
    } else if difference < 86_400 {
        format!("{} hour(s) ago", difference / 3_600)
    } else {
        format!("{} day(s) ago", difference / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeApi {
        calls: Mutex<Vec<String>>,
        save_result: Mutex<Option<CheckpointInfo>>,
        list_result: Mutex<Vec<CheckpointInfo>>,
        undo_result: Mutex<Option<CheckpointInfo>>,
        rewind_result: Mutex<Option<CheckpointInfo>>,
    }

    impl FakeApi {
        fn new() -> Self {
            Self::default()
        }
    }

    impl CheckpointApi for FakeApi {
        fn save(&self, message: &str) -> Result<Option<CheckpointInfo>> {
            self.calls.lock().unwrap().push(format!("save:{message}"));
            Ok(self.save_result.lock().unwrap().clone())
        }

        fn list(&self, limit: usize) -> Result<Vec<CheckpointInfo>> {
            self.calls.lock().unwrap().push(format!("list:{limit}"));
            Ok(self.list_result.lock().unwrap().clone())
        }

        fn undo(&self) -> Result<CheckpointInfo> {
            self.calls.lock().unwrap().push("undo".into());
            self.undo_result
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| NoniusError::Internal("fake undo missing".into()))
        }

        fn rewind(&self, target: &str) -> Result<CheckpointInfo> {
            self.calls.lock().unwrap().push(format!("rewind:{target}"));
            self.rewind_result
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| NoniusError::Internal("fake rewind missing".into()))
        }
    }

    fn info(short_id: &str, message: &str) -> CheckpointInfo {
        CheckpointInfo {
            id: format!("{short_id}0123456789abcdef"),
            short_id: short_id.to_owned(),
            message: message.to_owned(),
            created_at: 0,
        }
    }

    fn calls(api: &FakeApi) -> Vec<String> {
        api.calls.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn save_reports_saved_checkpoint_and_no_changes() {
        let temp = TempDir::new();
        let api = Arc::new(FakeApi {
            save_result: Mutex::new(Some(info("abc123456789", "manual"))),
            ..FakeApi::new()
        });
        let tool = CheckpointTool::with_shared(Arc::clone(&api));
        let output = tool
            .execute(
                json!({"action": "save", "message": "manual"}),
                &context(temp.path()),
            )
            .await
            .unwrap();
        assert_eq!(output.text, "Checkpoint saved: abc123456789 (manual)");

        *api.save_result.lock().unwrap() = None;
        let output = tool
            .execute(json!({"action": "save"}), &context(temp.path()))
            .await
            .unwrap();
        assert_eq!(output.text, "No changes since the latest checkpoint.");
    }

    #[tokio::test]
    async fn list_formats_entries_and_defaults_limit_to_ten() {
        let temp = TempDir::new();
        let api = Arc::new(FakeApi {
            list_result: Mutex::new(vec![
                info("aaaa11112222", "first"),
                info("bbbb33334444", "second"),
            ]),
            ..FakeApi::new()
        });
        let tool = CheckpointTool::with_shared(Arc::clone(&api));
        let output = tool
            .execute(json!({"action": "list"}), &context(temp.path()))
            .await
            .unwrap();
        assert!(output.text.starts_with("2 checkpoint(s):\n"));
        assert!(output.text.contains("1. aaaa11112222"));
        assert!(output.text.contains("first"));
        assert!(output.text.contains("2. bbbb33334444"));
        assert!(output.text.contains("second"));
        assert_eq!(calls(&api), vec!["list:10".to_string()]);

        let output = tool
            .execute(json!({"action": "list", "limit": 3}), &context(temp.path()))
            .await
            .unwrap();
        assert!(output.text.contains("2 checkpoint(s)"));
        assert_eq!(
            calls(&api),
            vec!["list:10".to_string(), "list:3".to_string()]
        );

        *api.list_result.lock().unwrap() = Vec::new();
        let output = tool
            .execute(json!({"action": "list"}), &context(temp.path()))
            .await
            .unwrap();
        assert_eq!(output.text, "No checkpoints yet.");
    }

    #[tokio::test]
    async fn model_cannot_restore_or_rewind_checkpoints() {
        let temp = TempDir::new();
        let api = Arc::new(FakeApi::new());
        let tool = CheckpointTool::with_shared(Arc::clone(&api));
        let undo = tool
            .execute(json!({"action": "undo"}), &context(temp.path()))
            .await
            .unwrap_err();
        assert!(undo.to_string().contains("unavailable to the model"));

        let rewind = tool
            .execute(json!({"action": "rewind"}), &context(temp.path()))
            .await
            .unwrap_err();
        assert!(rewind.to_string().contains("unavailable to the model"));
        assert_eq!(calls(&api), Vec::<String>::new());
    }
}
