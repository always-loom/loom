//! Show provider authentication status without displaying credential values.

use loom_core::CoreBuilder;

pub fn run(builder: &CoreBuilder) {
    let statuses = builder.auth_status();
    if statuses.is_empty() {
        println!("No providers are configured.");
        println!("Set a provider and api_key_env in loom.toml or ~/.loom/config.toml.");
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
                    "  Periksa keyring OS atau simpan kredensial lewat loom auth store/login."
                );
            } else if status.api_key_env.is_none() {
                println!("  Pasang api_key_env atau aktifkan api_key_keyring untuk provider ini.");
            }
        }
    }
}

#[derive(Debug, clap::Subcommand)]
pub enum AuthCommand {
    /// Simpan API key dari stdin ke keyring OS.
    Store { provider: String },
    /// Hapus kredensial provider dari keyring OS.
    Remove { provider: String },
    /// Masuk dengan OAuth device flow untuk provider bearer-compatible.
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

pub async fn change(command: AuthCommand) -> loom_protocol::Result<()> {
    use loom_core::{credentials, device_oauth};
    use loom_protocol::LoomError;
    use std::io::{self, IsTerminal, Read};

    match command {
        AuthCommand::Store { provider } => {
            if io::stdin().is_terminal() {
                return Err(LoomError::Config(
                    "alirkan API key melalui stdin dari sumber kredensial".into(),
                ));
            }
            let mut key = String::new();
            io::stdin()
                .take(16385)
                .read_to_string(&mut key)
                .map_err(|_| LoomError::Config("gagal membaca kredensial dari stdin".into()))?;
            if key.len() > 16384 {
                return Err(LoomError::Config("kredensial terlalu panjang".into()));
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
                    println!("Buka {uri} dan masukkan kode {code}.");
                }) => result?,
                signal = tokio::signal::ctrl_c() => {
                    signal.map_err(|_| LoomError::Internal("penanganan Ctrl+C gagal".into()))?;
                    return Err(LoomError::Cancelled);
                }
            }
        }
    }
    println!("Penyimpanan kredensial diperbarui.");
    Ok(())
}
