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
            if let Some(variable) = status.api_key_env {
                println!("  Set {variable} in the environment or a .env file.");
            } else {
                println!("  Add api_key_env for this provider.");
            }
        }
    }
    println!("API key values are never displayed; keyring authentication is not yet available.");
}
