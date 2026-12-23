//! Summarize numeric columns in workspace CSV files.

use crate::{
    bounded_output, parse_arguments, read_text_file, resolve_existing_path, tool_error, Tool,
    ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

const NAME: &str = "analyze_data_stats";
const MAX_ROWS: usize = 100_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    file_path: String,
}

#[derive(Default)]
struct ColumnStats {
    non_empty: usize,
    numeric: usize,
    sum: f64,
    min: f64,
    max: f64,
}

pub struct AnalyzeDataStatsTool;

#[async_trait]
impl Tool for AnalyzeDataStatsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Summarize row counts and numeric columns in a workspace CSV file.".into(),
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
        let text = read_text_file(context, &path, NAME).await?;
        let mut reader = csv::ReaderBuilder::new().from_reader(text.as_bytes());
        let headers = reader
            .headers()
            .map_err(|error| tool_error(NAME, format!("invalid CSV header: {error}")))?
            .clone();
        if headers.is_empty() {
            return Err(tool_error(NAME, "CSV file has no columns"));
        }

        let mut columns = headers
            .iter()
            .map(|header| (header.to_owned(), ColumnStats::default()))
            .collect::<Vec<_>>();
        let mut rows = 0usize;
        for record in reader.records() {
            if context.cancellation().is_cancelled() {
                return Err(nonius_protocol::NoniusError::Cancelled);
            }
            let record =
                record.map_err(|error| tool_error(NAME, format!("invalid CSV row: {error}")))?;
            rows += 1;
            if rows > MAX_ROWS {
                return Err(tool_error(
                    NAME,
                    format!("CSV exceeds the {MAX_ROWS}-row limit"),
                ));
            }
            for (index, (_, stats)) in columns.iter_mut().enumerate() {
                let Some(value) = record
                    .get(index)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                else {
                    continue;
                };
                stats.non_empty += 1;
                if let Ok(number) = value.parse::<f64>() {
                    if !number.is_finite() {
                        continue;
                    }
                    if stats.numeric == 0 {
                        stats.min = number;
                        stats.max = number;
                    } else {
                        stats.min = stats.min.min(number);
                        stats.max = stats.max.max(number);
                    }
                    stats.sum += number;
                    stats.numeric += 1;
                }
            }
        }

        let mut output = format!("Rows: {rows}\nColumns: {}\n", headers.len());
        for (name, stats) in columns {
            output.push_str(&format!("\n{name}: non-empty {}", stats.non_empty));
            if stats.numeric > 0 {
                output.push_str(&format!(
                    ", numeric {} (min {}, max {}, mean {:.6})",
                    stats.numeric,
                    stats.min,
                    stats.max,
                    stats.sum / stats.numeric as f64
                ));
            } else {
                output.push_str(", no numeric values");
            }
            output.push('\n');
        }
        Ok(bounded_output(output, context.max_output_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;

    #[tokio::test]
    async fn reports_numeric_statistics_and_text_columns() {
        let temp = TempDir::new();
        std::fs::write(
            temp.path().join("metrics.csv"),
            "name,value\nalpha,2\nbeta,4\n",
        )
        .unwrap();
        let output = AnalyzeDataStatsTool
            .execute(json!({"file_path":"metrics.csv"}), &context(temp.path()))
            .await
            .unwrap();

        assert!(output.text.contains("Rows: 2"));
        assert!(output
            .text
            .contains("value: non-empty 2, numeric 2 (min 2, max 4, mean 3.000000)"));
        assert!(output.text.contains("name: non-empty 2, no numeric values"));
    }

    #[tokio::test]
    async fn rejects_files_outside_workspace_and_malformed_csv() {
        let temp = TempDir::new();
        let outside = TempDir::new();
        std::fs::write(outside.path().join("data.csv"), "a\n1\n").unwrap();
        std::fs::write(temp.path().join("bad.csv"), "a,b\n1\n").unwrap();
        let context = context(temp.path());

        assert!(AnalyzeDataStatsTool
            .execute(json!({"file_path":"../data.csv"}), &context)
            .await
            .is_err());
        assert!(AnalyzeDataStatsTool
            .execute(json!({"file_path":"bad.csv"}), &context)
            .await
            .is_err());
    }
}
