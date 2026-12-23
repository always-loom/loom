//! List registered tools, including custom tools from configuration.

use nonius_core::CoreBuilder;
use nonius_protocol::Result;
use serde_json::Value;

/// Subcommands for the `tools` command.
#[derive(Debug, clap::Subcommand)]
pub enum ToolsCommand {
    /// List every registered tool and its input schema.
    List,
}

/// Run a tools subcommand.
pub fn run(builder: &CoreBuilder, command: ToolsCommand) -> Result<()> {
    let registry = builder.tool_registry()?;
    match command {
        ToolsCommand::List => {
            let mut definitions = registry.definitions();
            definitions.sort_by(|left, right| left.name.cmp(&right.name));
            for definition in definitions {
                println!("{}", definition.name);
                println!("  {}", definition.description);
                println!("  schema: {}", compact_json(&definition.input_schema));
            }
        }
    }
    Ok(())
}

fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
}
