//! Resolusi argumen tool dan ekspansi `@skill:` menjadi teks prompt.

use crate::invocables::argument_hint;
use nonius_protocol::{NoniusError, Result};
use serde_json::Value;

/// Convert slash-command arguments to a JSON object for a tool.
///
/// Rules: pass JSON objects through unchanged; pass raw text when the schema
/// has one required string; with no required fields, accept only empty input
/// and return `{}`. Otherwise, return a usage error.
pub(crate) fn tool_arguments(name: &str, schema: Option<&Value>, args: &str) -> Result<String> {
    let args = args.trim();
    let hint = schema.map_or_else(|| "[json]".to_owned(), argument_hint);
    let usage = || NoniusError::Config(format!("Usage: /{name} {hint}"));

    if args.starts_with('{') {
        let value: Value = serde_json::from_str(args).map_err(|_| usage())?;
        if !value.is_object() {
            return Err(usage());
        }
        return Ok(args.to_owned());
    }

    let required: Vec<&str> = schema
        .and_then(|schema| schema.get("required"))
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    if required.is_empty() {
        return if args.is_empty() {
            Ok("{}".into())
        } else {
            Err(usage())
        };
    }

    let single = required[0];
    let single_is_string = required.len() == 1
        && schema
            .and_then(|schema| schema.get("properties"))
            .and_then(|properties| properties.get(single))
            .and_then(|property| property.get("type"))
            .and_then(Value::as_str)
            == Some("string");

    if single_is_string {
        if args.is_empty() {
            return Err(usage());
        }
        let mut object = serde_json::Map::new();
        object.insert(single.to_owned(), Value::String(args.to_owned()));
        return Ok(Value::Object(object).to_string());
    }

    Err(usage())
}

/// Replace each `@skill:<name>` token with its skill body. Recognize tokens
/// only at word boundaries; perform one pass without recursive expansion.
pub(crate) fn expand_skill_mentions(
    text: &str,
    mut load: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    const PREFIX: &str = "@skill:";
    let mut output = String::new();
    let mut cursor = 0;

    while let Some(relative) = text[cursor..].find(PREFIX) {
        let start = cursor + relative;
        let previous = text[..start].chars().next_back();
        if previous.is_some_and(|character| {
            character.is_alphanumeric() || matches!(character, '_' | '-' | '.')
        }) {
            let next = start + PREFIX.len();
            output.push_str(&text[cursor..next]);
            cursor = next;
            continue;
        }

        let name_start = start + PREFIX.len();
        let name_end = text[name_start..]
            .char_indices()
            .find(|(_, character)| {
                character.is_whitespace()
                    || matches!(character, ',' | ';' | '!' | '?' | ')' | ']' | '}')
            })
            .map_or(text.len(), |(index, _)| name_start + index);
        let name = &text[name_start..name_end];
        if name.is_empty() {
            output.push_str(&text[cursor..name_start]);
            cursor = name_start;
            continue;
        }

        output.push_str(&text[cursor..start]);
        output.push_str(&load(name)?);
        cursor = name_end;
    }

    output.push_str(&text[cursor..]);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_arguments_accepts_json_and_single_string_schema() {
        assert_eq!(
            tool_arguments("grep", None, r#"{"pattern":"TODO"}"#).unwrap(),
            r#"{"pattern":"TODO"}"#
        );
        let schema = json!({
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"]
        });
        assert_eq!(
            tool_arguments("read", Some(&schema), " Cargo.toml ").unwrap(),
            r#"{"path":"Cargo.toml"}"#
        );
        assert!(tool_arguments("read", Some(&schema), "").is_err());
    }

    #[test]
    fn tool_arguments_requires_json_without_a_single_string_field() {
        let schema = json!({
            "type": "object",
            "properties": {"pattern": {"type": "string"}, "path": {"type": "string"}},
            "required": ["pattern", "path"]
        });
        assert!(tool_arguments("grep", Some(&schema), "TODO").is_err());
        assert_eq!(tool_arguments("read", None, "").unwrap(), "{}");
    }

    #[test]
    fn expands_mentions_at_word_boundaries_only() {
        assert_eq!(
            expand_skill_mentions("use @skill:pdf, then @skill:sheet!", |name| Ok(format!(
                "<{name}>"
            )))
            .unwrap(),
            "use <pdf>, then <sheet>!"
        );
        assert_eq!(
            expand_skill_mentions("mail a@skill:pdf", |_| Ok("nope".into())).unwrap(),
            "mail a@skill:pdf"
        );
    }
}
