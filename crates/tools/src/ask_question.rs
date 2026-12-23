//! Interactive multiple-choice question tool (`ask_question`).

use crate::{parse_arguments, Tool, ToolContext, ToolDefinition, ToolOutput};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
use serde::Deserialize;
use serde_json::{json, Value};

pub struct AskQuestionTool;

#[derive(Deserialize)]
struct AskQuestionArgs {
    question: String,
    options: Vec<String>,
    #[serde(default = "default_true")]
    allow_custom: bool,
}

fn default_true() -> bool {
    true
}

#[async_trait]
impl Tool for AskQuestionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "ask_question".into(),
            description: "Ask the user a multiple-choice question in an interactive prompt and wait for their selection. Ask for non-sensitive choices only. Never request passwords, keys, tokens, or payment credentials.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "question": {
                        "type": "string",
                        "description": "The question to display to the user."
                    },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 2,
                        "description": "The multiple-choice options for the user to select from."
                    },
                    "allow_custom": {
                        "type": "boolean",
                        "description": "Whether the user can type a custom answer instead of choosing an option. Defaults to true."
                    }
                },
                "required": ["question", "options"]
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let args: AskQuestionArgs = parse_arguments("ask_question", arguments)?;
        let question = args.question.trim();
        if question.is_empty() {
            return Err(NoniusError::Tool {
                name: "ask_question".into(),
                message: "question must not be empty".into(),
            });
        }
        let options: Vec<String> = args
            .options
            .into_iter()
            .map(|opt| opt.trim().to_owned())
            .filter(|opt| !opt.is_empty())
            .collect();
        if options.len() < 2 {
            return Err(NoniusError::Tool {
                name: "ask_question".into(),
                message: "at least two non-empty options are required".into(),
            });
        }

        let answer = context
            .ask_question(question, options, args.allow_custom)
            .await?;
        let text = match answer {
            Some(choice) => format!("User answered: {choice}"),
            None => "User cancelled the question.".into(),
        };
        Ok(ToolOutput::new(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QuestionHandler;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    struct StaticAnswer(Option<&'static str>);

    #[async_trait]
    impl QuestionHandler for StaticAnswer {
        async fn ask(&self, _: &str, _: Vec<String>, _: bool) -> Result<Option<String>> {
            Ok(self.0.map(str::to_owned))
        }
    }

    #[tokio::test]
    async fn returns_selected_or_cancelled_answer() {
        let dir = std::env::temp_dir();
        let ctx = ToolContext::new(&dir, CancellationToken::new())
            .unwrap()
            .with_question_handler(Arc::new(StaticAnswer(Some("git reset --soft HEAD~1"))));
        let out = AskQuestionTool
            .execute(
                json!({
                    "question": "Undo last commit?",
                    "options": ["git reset --hard HEAD~1", "git reset --soft HEAD~1"]
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(out.text, "User answered: git reset --soft HEAD~1");

        let cancelled_ctx = ToolContext::new(&dir, CancellationToken::new())
            .unwrap()
            .with_question_handler(Arc::new(StaticAnswer(None)));
        let cancelled = AskQuestionTool
            .execute(
                json!({
                    "question": "Undo last commit?",
                    "options": ["A", "B"]
                }),
                &cancelled_ctx,
            )
            .await
            .unwrap();
        assert_eq!(cancelled.text, "User cancelled the question.");
    }
}
