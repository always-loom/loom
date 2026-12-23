//! Tool contract for running one or more subagents in parallel.

use crate::{Tool, ToolApprovalHandler, ToolContext, ToolDefinition, ToolOutput};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// One delegated job passed to the `task` tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSpec {
    pub description: String,
    pub prompt: String,
    /// Optional provider mode: `build` (default) or `plan`.
    pub mode: Option<String>,
    /// Override the manager-wide worktree setting for this job.
    pub worktree: Option<bool>,
}

impl TaskSpec {
    pub fn new(description: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            prompt: prompt.into(),
            mode: None,
            worktree: None,
        }
    }

    fn from_value(value: &Value, index: usize) -> Result<Self> {
        let object = value.as_object().ok_or_else(|| NoniusError::Tool {
            name: "task".into(),
            message: format!("task #{index} must be a JSON object"),
        })?;
        let prompt = object
            .get("prompt")
            .and_then(Value::as_str)
            .filter(|prompt| !prompt.trim().is_empty())
            .ok_or_else(|| NoniusError::Tool {
                name: "task".into(),
                message: format!("task #{index} is missing a non-empty 'prompt'"),
            })?;
        let description = object
            .get("description")
            .and_then(Value::as_str)
            .filter(|description| !description.trim().is_empty())
            .map(|description| description.trim().to_string())
            .unwrap_or_else(|| format!("subtask {index}"));
        let mode = object
            .get("mode")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(mode) = &mode {
            let mode = mode.trim().to_ascii_lowercase();
            if mode != "build" && mode != "plan" {
                return Err(NoniusError::Tool {
                    name: "task".into(),
                    message: format!(
                        "task #{index} has unknown mode '{mode}'; expected build or plan"
                    ),
                });
            }
        }
        let worktree = object.get("worktree").and_then(Value::as_bool);
        Ok(Self {
            description: description.trim().to_string(),
            prompt: prompt.trim().to_string(),
            mode,
            worktree,
        })
    }
}

/// Request accepted by a [`TaskRunner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRequest {
    pub specs: Vec<TaskSpec>,
    pub max_concurrency: Option<usize>,
    pub worktree: Option<bool>,
}

impl TaskRequest {
    pub fn from_value(value: Value) -> Result<Self> {
        let object = value.as_object().ok_or_else(|| NoniusError::Tool {
            name: "task".into(),
            message: "task arguments must be a JSON object".into(),
        })?;
        let tasks = object
            .get("tasks")
            .or_else(|| object.get("subagents"))
            .or_else(|| object.get("parallel"))
            .and_then(Value::as_array)
            .ok_or_else(|| NoniusError::Tool {
                name: "task".into(),
                message: "task requires a non-empty 'tasks' array".into(),
            })?;
        if tasks.is_empty() {
            return Err(NoniusError::Tool {
                name: "task".into(),
                message: "task 'tasks' must not be empty".into(),
            });
        }
        let mut specs = Vec::with_capacity(tasks.len());
        for (index, item) in tasks.iter().enumerate() {
            if let Some(prompt) = item.as_str() {
                specs.push(TaskSpec {
                    description: format!("subtask {index}"),
                    prompt: prompt.trim().to_string(),
                    mode: None,
                    worktree: None,
                });
            } else {
                specs.push(TaskSpec::from_value(item, index)?);
            }
        }
        if specs.iter().any(|spec| spec.prompt.trim().is_empty()) {
            return Err(NoniusError::Tool {
                name: "task".into(),
                message: "task prompts must not be empty".into(),
            });
        }
        let max_concurrency = match object.get("max_concurrency") {
            Some(value) => {
                let value = value.as_u64().ok_or_else(|| NoniusError::Tool {
                    name: "task".into(),
                    message: "'max_concurrency' must be a positive integer".into(),
                })?;
                Some(usize::try_from(value).map_err(|_| NoniusError::Tool {
                    name: "task".into(),
                    message: "'max_concurrency' is too large".into(),
                })?)
            }
            None => None,
        };
        if max_concurrency == Some(0) {
            return Err(NoniusError::Tool {
                name: "task".into(),
                message: "'max_concurrency' must be greater than zero".into(),
            });
        }
        let worktree = object
            .get("worktree")
            .or_else(|| object.get("worktrees"))
            .and_then(Value::as_bool);
        Ok(Self {
            specs,
            max_concurrency,
            worktree,
        })
    }
}

/// Result of one subagent, returned to the parent model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutcome {
    pub id: String,
    pub description: String,
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
    pub duration_ms: u128,
    pub worktree: Option<String>,
}

impl TaskOutcome {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        success: bool,
        output: impl Into<String>,
        error: Option<String>,
        duration_ms: u128,
        worktree: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            success,
            output: output.into(),
            error,
            duration_ms,
            worktree,
        }
    }
}

/// Executes a batch of subagents. The host implements this with its agent runtime.
#[async_trait]
pub trait TaskRunner: Send + Sync {
    async fn run(
        &self,
        request: TaskRequest,
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
    ) -> Result<Vec<TaskOutcome>>;
}

fn outcome_json(outcome: &TaskOutcome) -> Value {
    json!({
        "id": outcome.id,
        "description": outcome.description,
        "success": outcome.success,
        "output": outcome.output,
        "error": outcome.error,
        "duration_ms": outcome.duration_ms,
        "worktree": outcome.worktree,
    })
}

/// The `task` tool: runs a batch of subagents and returns a JSON result.
pub struct TaskTool {
    runner: Arc<dyn TaskRunner>,
    approvals: Option<Arc<dyn ToolApprovalHandler>>,
}

impl TaskTool {
    pub fn new(runner: Arc<dyn TaskRunner>) -> Self {
        Self {
            runner,
            approvals: None,
        }
    }

    pub fn with_approvals(mut self, approvals: Option<Arc<dyn ToolApprovalHandler>>) -> Self {
        self.approvals = approvals;
        self
    }

    pub fn tool_definition() -> ToolDefinition {
        ToolDefinition {
            name: "task".into(),
            description: "Run one or more subagents in parallel. Pass a 'tasks' array of \
                 {description, prompt, mode?, worktree?}; returns a JSON object with \
                 'succeeded', 'failed', and per-task 'results'."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "description": "Subagents to run in parallel.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "description": {"type": "string"},
                                "prompt": {"type": "string"},
                                "mode": {"type": "string", "enum": ["build", "plan"]},
                                "worktree": {"type": "boolean"}
                            },
                            "required": ["prompt"],
                            "additionalProperties": true
                        }
                    },
                    "max_concurrency": {"type": "integer", "minimum": 1, "maximum": 64},
                    "worktree": {"type": "boolean"}
                },
                "required": ["tasks"],
                "additionalProperties": true
            }),
        }
    }
}

#[async_trait]
impl Tool for TaskTool {
    fn definition(&self) -> ToolDefinition {
        Self::tool_definition()
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let request = TaskRequest::from_value(arguments)?;
        let outcomes = self
            .runner
            .run(request, context.cancellation(), self.approvals.clone())
            .await?;
        let succeeded = outcomes.iter().filter(|outcome| outcome.success).count();
        let failed = outcomes.len().saturating_sub(succeeded);
        let results: Vec<Value> = outcomes.iter().map(outcome_json).collect();
        let text = serde_json::to_string_pretty(&json!({
            "succeeded": succeeded,
            "failed": failed,
            "results": results,
        }))
        .map_err(|error| NoniusError::Internal(format!("serialize task results: {error}")))?;
        Ok(ToolOutput::new(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingRunner {
        requests: Mutex<Vec<TaskRequest>>,
    }

    #[async_trait]
    impl TaskRunner for RecordingRunner {
        async fn run(
            &self,
            request: TaskRequest,
            _cancel: &CancellationToken,
            _approvals: Option<Arc<dyn ToolApprovalHandler>>,
        ) -> Result<Vec<TaskOutcome>> {
            self.requests.lock().unwrap().push(request);
            Ok(vec![TaskOutcome::new(
                "a", "first", true, "done", None, 3, None,
            )])
        }
    }

    #[tokio::test]
    async fn parses_tasks_and_returns_structured_results() {
        let runner = Arc::new(RecordingRunner {
            requests: Mutex::new(Vec::new()),
        });
        let tool = TaskTool::new(runner.clone());
        let output = tool
            .execute(
                json!({
                    "tasks": [
                        {"description": "first", "prompt": "do first"},
                        {"description": "second", "prompt": "do second", "mode": "plan"}
                    ],
                    "max_concurrency": 2
                }),
                &crate::test_support::context(std::path::Path::new(".")),
            )
            .await
            .unwrap();

        let requests = runner.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].specs.len(), 2);
        assert_eq!(requests[0].max_concurrency, Some(2));
        assert_eq!(requests[0].specs[1].mode.as_deref(), Some("plan"));
        drop(requests);

        let value: Value = serde_json::from_str(&output.text).unwrap();
        assert_eq!(value["succeeded"], 1);
        assert_eq!(value["failed"], 0);
        assert_eq!(value["results"][0]["id"], "a");
        assert_eq!(value["results"][0]["output"], "done");
    }

    #[tokio::test]
    async fn accepts_aliases_and_single_string_items() {
        let runner = Arc::new(RecordingRunner {
            requests: Mutex::new(Vec::new()),
        });
        let tool = TaskTool::new(runner.clone());
        tool.execute(
            json!({"parallel": ["one", "two"], "worktrees": true}),
            &crate::test_support::context(std::path::Path::new(".")),
        )
        .await
        .unwrap();

        let requests = runner.requests.lock().unwrap();
        assert_eq!(requests[0].specs.len(), 2);
        assert_eq!(requests[0].specs[0].description, "subtask 0");
        assert_eq!(requests[0].worktree, Some(true));
    }

    #[tokio::test]
    async fn rejects_missing_tasks_empty_lists_and_invalid_modes() {
        let runner = Arc::new(RecordingRunner {
            requests: Mutex::new(Vec::new()),
        });
        let tool = TaskTool::new(runner);
        let context = crate::test_support::context(std::path::Path::new("."));

        assert!(tool.execute(json!({}), &context).await.is_err());
        assert!(tool.execute(json!({"tasks": []}), &context).await.is_err());
        assert!(tool
            .execute(
                json!({"tasks": [{"description": "bad", "prompt": "x", "mode": "weird"}]}),
                &context
            )
            .await
            .is_err());
        assert!(tool
            .execute(
                json!({"tasks": [{"description": "bad", "prompt": "  "}]}),
                &context
            )
            .await
            .is_err());
    }
}
