//! Install, list, and remove plugins and marketplace indexes.

use clap::Subcommand;
use loom_core::CoreBuilder;
use loom_marketplace::MarketplaceIndex;
use loom_protocol::{LoomError, Result};
use std::path::Path;

/// Plugin commands.
#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Install a plugin from a marketplace, git URL, npm package, or local path.
    Install {
        /// Plugin name in a marketplace, git URL, `npx:` package, or local path.
        spec: String,
        /// Approve remote sources that execute code.
        #[arg(long)]
        yes: bool,
    },
    /// List installed plugins.
    List,
    /// Uninstall an installed plugin.
    Uninstall {
        /// Exact plugin name.
        name: String,
    },
    /// Manage marketplace indexes.
    Marketplace {
        #[command(subcommand)]
        command: MarketplaceCommand,
    },
}

/// Marketplace index commands.
#[derive(Debug, Subcommand)]
pub enum MarketplaceCommand {
    /// Add a marketplace from a local `marketplace.json` or directory.
    Add {
        /// Marketplace name used by `plugin install name@marketplace`.
        name: String,
        /// Path to a marketplace directory or `marketplace.json` file.
        path: String,
    },
    /// List configured marketplace indexes.
    List,
    /// Remove a marketplace index.
    Remove {
        /// Marketplace name.
        name: String,
    },
}

pub fn run(builder: &CoreBuilder, command: PluginCommand) -> Result<()> {
    let home = builder
        .data_home()
        .ok_or_else(|| LoomError::Config("data home not found; set LOOM_HOME".into()))?;

    match command {
        PluginCommand::Install { spec, yes } => {
            let plugin = loom_installer::install(&spec, home, yes)?;
            println!(
                "Installed {} {} from {} ({})",
                plugin.name,
                plugin.version,
                plugin.source,
                plugin.path.display()
            );
        }
        PluginCommand::List => {
            let plugins = loom_installer::installed(home)?;
            if plugins.is_empty() {
                println!("No plugins installed.");
                return Ok(());
            }
            for plugin in plugins {
                let revision = plugin
                    .revision
                    .as_deref()
                    .map(|value| format!(" @ {value}"))
                    .unwrap_or_default();
                println!(
                    "{}\t{}\t{}{}",
                    plugin.name, plugin.version, plugin.source, revision
                );
            }
        }
        PluginCommand::Uninstall { name } => {
            let removed = loom_installer::uninstall::uninstall(home, &name)?;
            if removed {
                println!("Uninstalled {name}.");
            } else {
                println!("Plugin {name} is not installed.");
            }
        }
        PluginCommand::Marketplace { command } => match command {
            MarketplaceCommand::Add { name, path } => {
                add_marketplace(home, &name, Path::new(&path))?
            }
            MarketplaceCommand::List => list_marketplaces(home)?,
            MarketplaceCommand::Remove { name } => {
                let path = home.join("marketplaces").join(format!("{name}.json"));
                if path.exists() {
                    std::fs::remove_file(&path).map_err(|source| {
                        LoomError::Config(format!("could not remove {}: {source}", path.display()))
                    })?;
                    println!("Removed marketplace {name}.");
                } else {
                    println!("Marketplace {name} is not configured.");
                }
            }
        },
    }
    Ok(())
}

fn add_marketplace(home: &Path, name: &str, path: &Path) -> Result<()> {
    let path = if path.is_dir() {
        path.join("marketplace.json")
    } else {
        path.to_path_buf()
    };
    let text = std::fs::read_to_string(&path).map_err(|source| {
        LoomError::Config(format!("could not read {}: {source}", path.display()))
    })?;
    let index = MarketplaceIndex::parse(&text)?;
    if index.name.is_empty() {
        return Err(LoomError::Config("marketplace.json has no name".into()));
    }
    let destination = home.join("marketplaces").join(format!("{name}.json"));
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|source| {
            LoomError::Config(format!("could not create marketplace directory: {source}"))
        })?;
    }
    let serialized = serde_json::to_string_pretty(&index).map_err(|source| {
        LoomError::Config(format!("could not serialize marketplace: {source}"))
    })?;
    std::fs::write(&destination, format!("{serialized}\n")).map_err(|source| {
        LoomError::Config(format!(
            "could not write {}: {source}",
            destination.display()
        ))
    })?;
    println!(
        "Added marketplace {} with {} plugin(s) from {}",
        index.name,
        index.plugins.len(),
        path.display()
    );
    Ok(())
}

fn list_marketplaces(home: &Path) -> Result<()> {
    let directory = home.join("marketplaces");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            println!("No marketplaces configured.");
            return Ok(());
        }
        Err(source) => {
            return Err(LoomError::Config(format!(
                "could not read marketplace directory {}: {source}",
                directory.display()
            )))
        }
    };
    let mut found = false;
    for entry in entries {
        let entry = entry.map_err(|source| {
            LoomError::Config(format!("could not read marketplace entry: {source}"))
        })?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let index = MarketplaceIndex::load(&path)?;
        println!("{}\t{} plugin(s)", index.name, index.plugins.len());
        found = true;
    }
    if !found {
        println!("No marketplaces configured.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    #[test]
    fn parses_plugin_commands() {
        assert!(crate::Cli::try_parse_from(["loom", "plugin", "list"]).is_ok());
        assert!(crate::Cli::try_parse_from(["loom", "plugin", "install", "demo", "--yes"]).is_ok());
        assert!(crate::Cli::try_parse_from(["loom", "plugin", "uninstall", "demo"]).is_ok());
        assert!(crate::Cli::try_parse_from([
            "loom",
            "plugin",
            "marketplace",
            "add",
            "demo",
            "/tmp/marketplace"
        ])
        .is_ok());
    }
}
