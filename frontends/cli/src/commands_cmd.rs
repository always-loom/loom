//! List or read custom slash commands without running a turn.

use clap::Subcommand;
use nonius_core::CoreBuilder;
use nonius_protocol::{NoniusError, Result};

/// Commands for listing and reading custom slash commands.
#[derive(Debug, Subcommand)]
pub enum CommandsCommand {
    /// List all custom slash commands.
    List,
    /// Print the body of a custom slash command.
    Load {
        /// Exact command name.
        name: String,
    },
}

pub fn run(builder: &CoreBuilder, command: CommandsCommand) -> Result<()> {
    let index = builder.command_index()?;
    match command {
        CommandsCommand::List => println!("{}", index.render_list()),
        CommandsCommand::Load { name } => {
            let command = index.get(&name).ok_or_else(|| {
                let available = index.names().collect::<Vec<_>>().join(", ");
                NoniusError::Config(if available.is_empty() {
                    format!("unknown command '{name}'; no custom slash commands are configured")
                } else {
                    format!("unknown command '{name}'; available: {available}")
                })
            })?;
            println!("{}", command.body);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    #[test]
    fn parses_list_and_load_commands() {
        assert!(crate::Cli::try_parse_from(["nonius", "commands", "list"]).is_ok());
        assert!(crate::Cli::try_parse_from(["nonius", "commands", "load", "review"]).is_ok());
    }
}
