//! Inspect skills without running a turn.

use clap::Subcommand;
use loom_core::CoreBuilder;
use loom_protocol::{LoomError, Result};

/// Commands for listing and reading skills.
#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// List all indexed skills, including disabled ones and warnings.
    List,
    /// Print the full instructions for a skill.
    Load {
        /// Exact skill name.
        name: String,
    },
}

pub fn run(builder: &CoreBuilder, command: SkillCommand) -> Result<()> {
    let index = builder.skills_index()?;
    match command {
        SkillCommand::List => println!("{}", index.render_list()),
        SkillCommand::Load { name } => {
            let body = index.load_content(&name).map_err(|error| {
                LoomError::Config(format!("could not load skill '{name}': {error}"))
            })?;
            println!("{body}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    #[test]
    fn parses_list_and_load_commands() {
        assert!(crate::Cli::try_parse_from(["loom", "skills", "list"]).is_ok());
        assert!(crate::Cli::try_parse_from(["loom", "skills", "load", "example"]).is_ok());
    }
}
