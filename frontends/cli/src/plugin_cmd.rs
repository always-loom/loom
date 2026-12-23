//! Install, list, and remove plugins and marketplace indexes.

use clap::Subcommand;
use nonius_core::CoreBuilder;
use nonius_installer::marketplace;
use nonius_marketplace::MarketplaceIndex;
use nonius_protocol::{NoniusError, Result};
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
    /// Verify installed plugins against nonius.lock.
    Verify,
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
    /// Add a local marketplace or an HTTPS Git repository pinned to a commit.
    Add {
        /// Marketplace name used by `plugin install name@marketplace`.
        name: String,
        /// Local path or HTTPS repository URL followed by #<commit>.
        path: String,
        /// Approve adding a remote marketplace after reviewing its pin.
        #[arg(long)]
        yes: bool,
    },
    /// Inspect an HTTPS marketplace at a pinned commit without registering it.
    Preview {
        /// HTTPS repository URL followed by #<commit>.
        source: String,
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
        .ok_or_else(|| NoniusError::Config("data home not found; set NONIUS_HOME".into()))?;

    match command {
        PluginCommand::Install { spec, yes } => {
            let plugin = nonius_installer::install(&spec, home, yes)?;
            println!(
                "Installed {} {} from {} ({})",
                plugin.name,
                plugin.version,
                plugin.source,
                plugin.path.display()
            );
        }
        PluginCommand::List => {
            let plugins = nonius_installer::installed(home)?;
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
        PluginCommand::Verify => {
            let statuses = nonius_installer::verify::verify_installed(home)?;
            let mut ok = true;
            if statuses.is_empty() {
                println!("No plugins installed.");
                return Ok(());
            }
            for status in statuses {
                let marker = if status.ok {
                    "[ok]"
                } else {
                    ok = false;
                    "[fail]"
                };
                println!(
                    "{marker} {} {}: {}",
                    status.name, status.version, status.detail
                );
            }
            if !ok {
                return Err(NoniusError::Config(
                    "one or more plugins failed verification".into(),
                ));
            }
        }
        PluginCommand::Uninstall { name } => {
            let removed = nonius_installer::uninstall::uninstall(home, &name)?;
            if removed {
                println!("Uninstalled {name}.");
            } else {
                println!("Plugin {name} is not installed.");
            }
        }
        PluginCommand::Marketplace { command } => match command {
            MarketplaceCommand::Add { name, path, yes } => {
                marketplace::index_path(home, &name)?;
                if path.starts_with("https://") {
                    if !yes {
                        return Err(NoniusError::Config("review the pinned remote with plugin marketplace preview, then use --yes to add it".into()));
                    }
                    let index = marketplace::preview(&path)?;
                    marketplace::save(home, &name, &index)?;
                    show_preview(&index);
                } else {
                    add_marketplace(home, &name, Path::new(&path))?;
                }
            }
            MarketplaceCommand::Preview { source } => show_preview(&marketplace::preview(&source)?),
            MarketplaceCommand::List => list_marketplaces(home)?,
            MarketplaceCommand::Remove { name } => {
                let path = marketplace::index_path(home, &name)?;
                if path.exists() {
                    std::fs::remove_file(&path).map_err(|source| {
                        NoniusError::Config(format!(
                            "could not remove {}: {source}",
                            path.display()
                        ))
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
        NoniusError::Config(format!("could not read {}: {source}", path.display()))
    })?;
    let index = MarketplaceIndex::parse(&text)?;
    if index.name.is_empty() {
        return Err(NoniusError::Config("marketplace.json has no name".into()));
    }
    let mut index = index;
    index.verified_origin = None;
    marketplace::save(home, name, &index)?;
    println!(
        "Added marketplace {} with {} plugin(s) from {}",
        index.name,
        index.plugins.len(),
        path.display()
    );
    Ok(())
}

fn show_preview(index: &MarketplaceIndex) {
    println!(
        "{:?} · {}",
        index.name,
        index.verified_origin.as_deref().unwrap_or_default()
    );
    for plugin in &index.plugins {
        println!("{}	{:?}	{}", plugin.name, plugin.version, plugin.source);
    }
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
            return Err(NoniusError::Config(format!(
                "could not read marketplace directory {}: {source}",
                directory.display()
            )))
        }
    };
    let mut found = false;
    for entry in entries {
        let entry = entry.map_err(|source| {
            NoniusError::Config(format!("could not read marketplace entry: {source}"))
        })?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let index = MarketplaceIndex::load(&path)?;
        println!(
            "{:?}\t{} plugin(s)\t{}",
            index.name,
            index.plugins.len(),
            index.verified_origin.as_deref().unwrap_or("local")
        );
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
        assert!(crate::Cli::try_parse_from(["nonius", "plugin", "list"]).is_ok());
        assert!(
            crate::Cli::try_parse_from(["nonius", "plugin", "install", "demo", "--yes"]).is_ok()
        );
        assert!(crate::Cli::try_parse_from(["nonius", "plugin", "uninstall", "demo"]).is_ok());
        assert!(crate::Cli::try_parse_from([
            "nonius",
            "plugin",
            "marketplace",
            "add",
            "demo",
            "/tmp/marketplace"
        ])
        .is_ok());
    }
}
