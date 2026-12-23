//! Subperintah `nonius model` (list, default, remove).

use clap::Subcommand;
use nonius_core::provider_setup::{load_config_here, remove_model_here, set_default_model_here};
use nonius_protocol::Result;

#[derive(Debug, Subcommand)]
pub enum ModelCommand {
    /// List configured models and mark the active default.
    List,
    /// Set the global default_model.
    Default {
        /// Model ID to set as default.
        id: String,
    },
    /// Remove a configured model.
    Remove {
        /// Model ID to remove.
        id: String,
    },
}

pub fn run(command: ModelCommand) -> Result<()> {
    match command {
        ModelCommand::List => {
            let config = load_config_here()?;
            if config.models.is_empty() {
                println!("No models are configured.");
                return Ok(());
            }
            for (id, model) in &config.models {
                let marker = if config.active_model.as_deref() == Some(id.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {id}\tprovider={}", model.provider);
            }
            Ok(())
        }
        ModelCommand::Default { id } => {
            set_default_model_here(&id)?;
            println!("Default model set to '{id}'.");
            Ok(())
        }
        ModelCommand::Remove { id } => {
            remove_model_here(&id)?;
            println!("Removed model '{id}'.");
            Ok(())
        }
    }
}
