//! Registry tool dinamis dan kumpulan tool bawaan workspace.

use crate::{
    apply_patch::ApplyPatchTool, edit::EditTool, glob::GlobTool, grep::GrepTool, read::ReadTool,
    shell::ShellTool, write::WriteTool, Tool, ToolContext, ToolDefinition, ToolOutput,
};
use loom_protocol::{LoomError, Result};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mendaftarkan seluruh tool dasar; shell hanya dapat dijalankan setelah diizinkan pemanggil.
    pub fn with_defaults() -> Result<Self> {
        let mut registry = Self::new();
        registry.register(ReadTool)?;
        registry.register(WriteTool)?;
        registry.register(EditTool)?;
        registry.register(GrepTool)?;
        registry.register(GlobTool)?;
        registry.register(ShellTool::detect()?)?;
        registry.register(ApplyPatchTool)?;
        Ok(registry)
    }

    pub fn register<T: Tool + 'static>(&mut self, tool: T) -> Result<()> {
        self.register_shared(Arc::new(tool))
    }

    pub fn register_shared(&mut self, tool: Arc<dyn Tool>) -> Result<()> {
        let definition = tool.definition();
        if definition.name.trim().is_empty()
            || !definition
                .name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(LoomError::Config(
                "nama tool harus berisi huruf, angka, atau garis bawah".into(),
            ));
        }
        if self.tools.contains_key(&definition.name) {
            return Err(LoomError::Config(format!(
                "tool '{}' sudah terdaftar",
                definition.name
            )));
        }
        self.tools.insert(definition.name, tool);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools.values().map(|tool| tool.definition()).collect()
    }

    /// Menyediakan informasi OS dan shell aktif untuk prompt model.
    pub fn runtime_context(&self) -> Vec<String> {
        self.tools
            .values()
            .filter_map(|tool| tool.runtime_context())
            .collect()
    }

    pub async fn execute(
        &self,
        name: &str,
        arguments: Value,
        context: &ToolContext,
    ) -> Result<ToolOutput> {
        let tool = self.tools.get(name).ok_or_else(|| LoomError::Tool {
            name: name.into(),
            message: "tool tidak terdaftar".into(),
        })?;
        tool.execute(arguments, context).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::json;

    struct EchoTool;

    #[async_trait]
    impl Tool for EchoTool {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "echo".into(),
                description: "Mengembalikan teks yang diberikan.".into(),
                input_schema: json!({"type": "object"}),
            }
        }

        async fn execute(&self, arguments: Value, _: &ToolContext) -> Result<ToolOutput> {
            Ok(ToolOutput::new(arguments.to_string()))
        }
    }

    #[tokio::test]
    async fn registers_executes_and_lists_tool_definitions() {
        let mut registry = ToolRegistry::new();
        registry.register(EchoTool).unwrap();
        let temp = crate::test_support::TempDir::new();
        let context = crate::test_support::context(temp.path());

        let output = registry
            .execute("echo", json!({"value": "ok"}), &context)
            .await
            .unwrap();
        assert_eq!(output.text, r#"{"value":"ok"}"#);
        assert_eq!(registry.definitions()[0].name, "echo");
    }

    #[test]
    fn refuses_empty_invalid_and_duplicate_tool_names() {
        let mut registry = ToolRegistry::new();
        registry.register(EchoTool).unwrap();

        struct InvalidName;
        #[async_trait]
        impl Tool for InvalidName {
            fn definition(&self) -> ToolDefinition {
                ToolDefinition {
                    name: "bad name".into(),
                    description: String::new(),
                    input_schema: json!({"type": "object"}),
                }
            }

            async fn execute(&self, _: Value, _: &ToolContext) -> Result<ToolOutput> {
                Ok(ToolOutput::new(""))
            }
        }

        assert!(registry.register(InvalidName).is_err());
        assert!(registry.register(EchoTool).is_err());
    }

    #[tokio::test]
    async fn reports_unknown_tool_calls() {
        let registry = ToolRegistry::new();
        let temp = crate::test_support::TempDir::new();
        let context = crate::test_support::context(temp.path());

        let error = registry
            .execute("missing", json!({}), &context)
            .await
            .unwrap_err();
        assert!(matches!(error, LoomError::Tool { .. }));
    }
}
