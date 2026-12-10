//! Katalog terpadu command, tool, MCP, dan skill untuk picker frontend.

use serde_json::Value;

/// Asal sebuah item yang bisa dipanggil dari picker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocableKind {
    Builtin,
    Custom,
    Skill,
    Tool,
    Mcp,
}

/// Satu item yang bisa dipilih dan dipanggil dari slash/mention picker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invocable {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub kind: InvocableKind,
}

/// Ringkasan argumen dari JSON Schema tool: nama field `required`.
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

/// Buang nama yang sudah muncul lebih awal; kemunculan pertama menang.
pub(crate) fn dedupe(items: Vec<Invocable>) -> Vec<Invocable> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.name.clone()))
        .collect()
}
