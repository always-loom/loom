//! Unified command, tool, MCP, and skill catalog for frontend pickers.

use serde_json::Value;

/// Origin of an item that can be invoked from a picker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocableKind {
    Builtin,
    Custom,
    Skill,
    Tool,
    Mcp,
}

/// An item that can be selected and invoked from the slash or mention picker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invocable {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub kind: InvocableKind,
}

/// Summarize tool arguments from JSON Schema: names of `required` fields.
pub fn argument_hint(schema: &Value) -> String {
    let required = schema.get("required").and_then(Value::as_array);
    let names: Vec<&str> = required
        .map(|values| values.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if names.is_empty() {
        return "[json]".into();
    }
    names
        .iter()
        .map(|name| format!("<{name}>"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Remove duplicate names; keep the first occurrence.
pub(crate) fn dedupe(items: Vec<Invocable>) -> Vec<Invocable> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.name.clone()))
        .collect()
}
