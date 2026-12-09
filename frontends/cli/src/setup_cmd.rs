//! Konfigurasi awal dari terminal atau dari opsi untuk Ollama.

use loom_core::{credentials, CoreBuilder};
use loom_protocol::{LoomError, Result};
use std::{
    fs::{self, OpenOptions},
    io::{self, IsTerminal, Write},
    path::Path,
};

struct Provider {
    id: &'static str,
    name: &'static str,
    key_env: Option<&'static str>,
    default_model: Option<&'static str>,
}

const OLLAMA: Provider = Provider {
    id: "ollama",
    name: "Ollama (local)",
    key_env: None,
    default_model: Some("llama3.2"),
};

const PROVIDERS: &[Provider] = &[
    Provider {
        id: "openai",
        name: "OpenAI",
        key_env: Some("OPENAI_API_KEY"),
        default_model: None,
    },
    Provider {
        id: "anthropic",
        name: "Anthropic",
        key_env: Some("ANTHROPIC_API_KEY"),
        default_model: None,
    },
    Provider {
        id: "gemini",
        name: "Google Gemini",
        key_env: Some("GEMINI_API_KEY"),
        default_model: None,
    },
    OLLAMA,
];

const OPTIONS_TEMPLATE: &str = include_str!("../templates/setup-options.toml");
const ENV_TEMPLATE: &str = include_str!("../templates/setup.env.example");

pub fn interactive(project_root: &Path) -> Result<()> {
    let path = CoreBuilder::global_config_path()?;
    match path.symlink_metadata() {
        Ok(_) => {
            println!(
                "Configuration already exists at {}. Use loom config to inspect it.",
                path.display()
            );
            write_env_example(project_root);
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(LoomError::Config(format!(
                "failed to inspect {}: {error}",
                path.display()
            )));
        }
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(LoomError::Config("loom setup needs an interactive terminal; use loom setup --model <id> for unattended Ollama setup".into()));
    }

    println!("Loom setup\nChoose your model provider:");
    for (index, provider) in PROVIDERS.iter().enumerate() {
        println!("  {}) {}", index + 1, provider.name);
    }
    let provider = loop {
        let selection = prompt("Provider [1-4, q to cancel]: ")?;
        if selection.eq_ignore_ascii_case("q") {
            return Err(LoomError::Cancelled);
        }
        if let Some(provider) = selection
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| PROVIDERS.get(i))
        {
            break provider;
        }
        println!("Enter a number from the list.");
    };

    let model = loop {
        let label = match provider.default_model {
            Some(default) => format!("Model ID [{default}]: "),
            None => "Model ID: ".into(),
        };
        let entered = prompt(&label)?;
        let model = if entered.is_empty() {
            provider.default_model.map_or(entered, str::to_owned)
        } else {
            entered
        };
        if valid_model(&model) {
            break model;
        }
        println!("Enter a model ID using letters, digits, or . _ - : /.");
    };

    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| {
            LoomError::Config(format!("failed to create {}: {error}", directory.display()))
        })?;
    }
    let use_keyring = match provider.key_env {
        Some(variable) => configure_key(provider, variable)?,
        None => false,
    };
    write_config(&path, &render_config(provider, &model, use_keyring))?;
    write_env_example(project_root);
    if provider.id == OLLAMA.id {
        println!("Start Ollama and run `ollama pull {model}` if the model is not installed.");
    }
    println!("Setup complete. Run `loom` to open the TUI.");
    Ok(())
}

fn configure_key(provider: &Provider, variable: &str) -> Result<bool> {
    if std::env::var(variable).is_ok_and(|key| !key.trim().is_empty()) {
        println!("Using {variable} from the environment.");
        return Ok(false);
    }
    if credentials::load(provider.id).is_ok_and(|key| key.is_some()) {
        println!("Using the API key already saved in the OS credential store.");
        return Ok(true);
    }
    let key = rpassword::prompt_password("Enter your API key (hidden, Enter to skip): ")
        .map_err(|error| LoomError::Config(format!("failed to read API key: {error}")))?;
    if key.trim().is_empty() {
        println!(
            "Set {variable} in .env or your environment before using {}.",
            provider.name
        );
        return Ok(false);
    }
    credentials::store(provider.id, key, None).map_err(|error| {
        LoomError::Config(format!("{error}. Unlock the OS credential store or set {variable} in your environment and run loom setup again."))
    })?;
    println!("API key saved in the OS credential store.");
    Ok(true)
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout()
        .flush()
        .map_err(|_| LoomError::Config("failed to display the setup prompt".into()))?;
    let mut line = String::new();
    if io::stdin()
        .read_line(&mut line)
        .map_err(|_| LoomError::Config("failed to read setup input".into()))?
        == 0
    {
        return Err(LoomError::Cancelled);
    }
    Ok(line.trim().to_owned())
}

fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':' | b'/')
        })
}

fn render_config(provider: &Provider, model: &str, use_keyring: bool) -> String {
    let id = provider.id;
    let mut output = format!(
        "# Opsi berawalan # memakai pengaturan bawaan. Hapus # pada opsi yang ingin diubah.\n\nversion = 1\ndefault_model = \"{model}\"\n# active_profile = \"work\"\n\n[providers.{id}]\n# base_url = \"https://api.example.com/v1\"\n# prompt_cache = false\n"
    );
    if let Some(variable) = provider.key_env {
        output.push_str(&format!("api_key_env = \"{variable}\"\n"));
        if use_keyring {
            output.push_str("api_key_keyring = true\n");
        } else {
            output.push_str("# api_key_keyring = true\n");
        }
    }
    output.push_str(&format!("\n[models.\"{model}\"]\nprovider = \"{id}\"\n"));
    output.push_str(OPTIONS_TEMPLATE);
    output
}

pub fn project_ollama(root: &Path, model: &str) -> Result<()> {
    if !valid_model(model) {
        return Err(LoomError::Config("invalid Ollama model ID".into()));
    }
    write_config(
        &root.join("loom.toml"),
        &render_config(&OLLAMA, model, false),
    )?;
    write_env_example(root);
    Ok(())
}

fn write_config(path: &Path, output: &str) -> Result<()> {
    write_new_file(path, output).map_err(|error| {
        LoomError::Config(format!("failed to write {}: {error}", path.display()))
    })?;
    println!("Created configuration at {}.", path.display());
    Ok(())
}

fn write_env_example(root: &Path) {
    let path = root.join(".env.example");
    match write_new_file(&path, ENV_TEMPLATE) {
        Ok(()) => println!(
            "Created {}. Copy it to .env to set optional variables.",
            path.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => eprintln!("Could not write {}: {error}", path.display()),
    }
}

fn write_new_file(path: &Path, output: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(error) = file.write_all(output.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_setup_records_only_credential_sources() {
        let cloud = &PROVIDERS[0];
        let from_keyring = render_config(cloud, "some-model", true);
        assert!(from_keyring.contains("api_key_keyring = true"));
        assert!(from_keyring.contains("api_key_env = \"OPENAI_API_KEY\""));
        let from_env = render_config(cloud, "some-model", false);
        assert!(!from_env
            .lines()
            .any(|line| line.starts_with("api_key_keyring")));
    }

    #[test]
    fn ollama_setup_accepts_tags_and_rejects_toml_delimiters() {
        assert!(valid_model("namespace/model:latest"));
        assert!(!valid_model("model\"\n[providers.other]"));
        let local_config = render_config(&OLLAMA, "model:latest", false);
        assert!(!local_config.lines().any(|line| line.starts_with("api_key")));
    }

    #[test]
    fn setup_preserves_existing_project_files() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        fs::write(root.join(".env.example"), "# Template khusus proyek").unwrap();
        fs::write(root.join(".env"), "# Konfigurasi proyek").unwrap();

        project_ollama(root, "local:latest").unwrap();
        let config = fs::read_to_string(root.join("loom.toml")).unwrap();
        assert!(project_ollama(root, "another-model").is_err());

        assert_eq!(fs::read_to_string(root.join("loom.toml")).unwrap(), config);
        assert_eq!(
            fs::read_to_string(root.join(".env")).unwrap(),
            "# Konfigurasi proyek"
        );
        assert_eq!(
            fs::read_to_string(root.join(".env.example")).unwrap(),
            "# Template khusus proyek"
        );
    }
}
