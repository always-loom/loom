//! Show provider authentication status without displaying credential values.

use nonius_core::CoreBuilder;

pub fn run(builder: &CoreBuilder) {
    let statuses = builder.auth_status();
    if statuses.is_empty() {
        println!("No providers are configured.");
        println!("Set a provider and api_key_env in nonius.toml or ~/.nonius/config.toml.");
        return;
    }

    for status in statuses {
        let active = if status.active { " (active)" } else { "" };
        let result = if status.configured {
            "credentials are available"
        } else if status.optional {
            "API key is optional"
        } else {
            "credentials are not available"
        };
        println!("{}{}: {result}", status.provider, active);
        if !status.configured && !status.optional {
            if let Some(variable) = status.api_key_env.as_deref() {
                println!("  Set {variable} in the environment or a .env file.");
            }
            if status.keyring {
                println!(
                    "  Check the OS keyring or store credentials with nonius auth store/login."
                );
            } else if status.api_key_env.is_none() {
                println!("  Set api_key_env or enable api_key_keyring for this provider.");
            }
        }
    }
}

#[derive(Debug, clap::Subcommand)]
pub enum AuthCommand {
    /// Store an API key from stdin in the OS keyring.
    Store { provider: String },
    /// Remove provider credentials from the OS keyring.
    Remove { provider: String },
    /// Sign in with OAuth device flow for a provider that accepts bearer tokens.
    Login {
        provider: String,
        #[arg(long)]
        device_url: String,
        #[arg(long)]
        token_url: String,
        #[arg(long)]
        client_id: String,
        #[arg(long)]
        scope: Option<String>,
    },
}

pub async fn change(command: AuthCommand) -> nonius_protocol::Result<()> {
    use nonius_core::{credentials, device_oauth};
    use nonius_protocol::NoniusError;
    use std::io::{self, IsTerminal, Read};

    match command {
        AuthCommand::Store { provider } => {
            if io::stdin().is_terminal() {
                return Err(NoniusError::Config(
                    "pipe the API key from your credential source into stdin".into(),
                ));
            }
            let mut key = String::new();
            io::stdin()
                .take(16385)
                .read_to_string(&mut key)
                .map_err(|_| NoniusError::Config("failed to read credentials from stdin".into()))?;
            if key.len() > 16384 {
                return Err(NoniusError::Config("the credential is too long".into()));
            }
            credentials::store(
                &provider,
                key.trim_end_matches(['\r', '\n']).to_owned(),
                None,
            )?;
        }
        AuthCommand::Remove { provider } => credentials::remove(&provider)?,
        AuthCommand::Login {
            provider,
            device_url,
            token_url,
            client_id,
            scope,
        } => {
            let options = device_oauth::DeviceConfig {
                device_url,
                token_url,
                client_id,
                scope,
            };
            tokio::select! {
                result = device_oauth::login(&provider, options, |uri, code| {
                    println!("Open {uri} and enter code {code}.");
                }) => result?,
                signal = tokio::signal::ctrl_c() => {
                    signal.map_err(|_| NoniusError::Internal("failed to handle Ctrl+C".into()))?;
                    return Err(NoniusError::Cancelled);
                }
            }
        }
    }
    println!("Updated the credential store.");
    Ok(())
}
