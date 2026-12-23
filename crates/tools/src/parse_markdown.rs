//! Extract readable text from workspace Markdown files.

use crate::{
    bounded_output, parse_arguments, read_text_file, resolve_existing_path, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Deserialize;
use serde_json::{json, Value};

const NAME: &str = "parse_markdown";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    file_path: String,
}

pub struct ParseMarkdownTool;

#[async_trait]
impl Tool for ParseMarkdownTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Extract plain readable text from a Markdown file in the workspace."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {"file_path": {"type": "string"}},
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
        let markdown = read_text_file(context, &path, NAME).await?;
        let mut options = Options::empty();
        options.insert(Options::ENABLE_TABLES);
        options.insert(Options::ENABLE_STRIKETHROUGH);
        options.insert(Options::ENABLE_TASKLISTS);
        let mut output = String::new();
        for event in Parser::new_ext(&markdown, options) {
            if context.cancellation().is_cancelled() {
                return Err(nonius_protocol::NoniusError::Cancelled);
            }
            match event {
                Event::Text(text) | Event::Code(text) => output.push_str(&text),
                Event::SoftBreak | Event::HardBreak => output.push('\n'),
                Event::Rule => output.push_str("\n---\n"),
                Event::TaskListMarker(checked) => {
                    output.push_str(if checked { "[x] " } else { "[ ] " })
                }
                Event::Start(
                    Tag::Paragraph | Tag::Heading { .. } | Tag::Item | Tag::CodeBlock(_),
                ) => {
                    if !output.is_empty() && !output.ends_with('\n') {
                        output.push('\n');
                    }
                }
                Event::End(
                    TagEnd::Paragraph
                    | TagEnd::Heading(_)
                    | TagEnd::Item
                    | TagEnd::CodeBlock
                    | TagEnd::TableCell
                    | TagEnd::TableRow,
                ) if !output.is_empty() && !output.ends_with('\n') => {
                    output.push('\n');
                }
                _ => {}
            }
        }
        Ok(bounded_output(
            output.trim().to_owned(),
            context.max_output_bytes(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;

    #[tokio::test]
    async fn extracts_heading_paragraph_list_and_code_text() {
        let temp = TempDir::new();
        std::fs::write(
            temp.path().join("guide.md"),
            "# Hello\n\nA **bold** line.\n\n- first\n- second\n\n`code`\n",
        )
        .unwrap();
        let output = ParseMarkdownTool
            .execute(json!({"file_path":"guide.md"}), &context(temp.path()))
            .await
            .unwrap();

        assert!(output.text.contains("Hello"));
        assert!(output.text.contains("A bold line."));
        assert!(output.text.contains("first"));
        assert!(output.text.contains("code"));
    }

    #[tokio::test]
    async fn rejects_paths_outside_workspace() {
        let temp = TempDir::new();
        assert!(ParseMarkdownTool
            .execute(json!({"file_path":"../private.md"}), &context(temp.path()))
            .await
            .is_err());
    }
}
