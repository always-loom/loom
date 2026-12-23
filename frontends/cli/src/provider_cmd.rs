//! Subperintah `nonius provider` dan setup interaktif berbasis deteksi model.

use clap::{Args, Subcommand};
use nonius_core::{
    credentials,
    provider_setup::{
        chat_base, discover_target, discover_target_details, install_provider_here_with_metadata,
        load_config_here, load_config_resolved_here, local_environment, metadata_from_discovered,
        prepare_provider_here, remove_provider_here, target_for_request, target_for_saved,
        validate_model_id, KeyringStore,
    },
    AddProviderOutcome, AddProviderRequest, CoreBuilder, Credential, DiscoveredModel, KeySource,
    ModelMetadata, Preset, PRESETS,
};
use nonius_protocol::{NoniusError, Result};
use std::{
    fs::OpenOptions,
    io::{self, IsTerminal, Read, Write},
    path::Path,
};

const MAX_DISPLAYED_MODELS: usize = 20;

#[derive(Debug, Subcommand)]
pub enum ProviderCommand {
    /// Add a provider endpoint, detect its models, and save the choice.
    Add(AddProviderArgs),
    /// List configured providers.
    List,
    /// Remove a configured provider and its models.
    Remove {
        /// Provider ID to remove.
        id: String,
    },
    /// Test connectivity and authentication for a configured provider.
    Test {
        /// Provider ID to test.
        id: String,
    },
}

#[derive(Debug, Args)]
pub struct AddProviderArgs {
    /// Provider preset: openai, anthropic, gemini, ollama, or custom.
    #[arg(long)]
    pub provider: Option<String>,
    /// Endpoint URL (required for custom; optional override for built-in presets).
    #[arg(long)]
    pub endpoint: Option<String>,
    /// Explicit provider ID for custom endpoints.
    #[arg(long)]
    pub id: Option<String>,
    /// Model ID to register without running interactive model selection.
    #[arg(long)]
    pub model: Option<String>,
    /// Read the API key from standard input.
    #[arg(long)]
    pub key_stdin: bool,
    /// Name of the environment variable holding the API key.
    #[arg(long)]
    pub key_env: Option<String>,
}

pub async fn run(command: ProviderCommand) -> Result<()> {
    match command {
        ProviderCommand::Add(args) => add(args, false).await,
        ProviderCommand::List => list_providers(),
        ProviderCommand::Remove { id } => {
            remove_provider_here(&id)?;
            println!("Removed provider '{id}'.");
            Ok(())
        }
        ProviderCommand::Test { id } => test_provider(&id).await,
    }
}

fn list_providers() -> Result<()> {
    let config = load_config_here()?;
    if config.providers.is_empty() {
        println!("No providers are configured.");
        return Ok(());
    }
    for (id, provider) in &config.providers {
        let endpoint = provider.base_url.as_deref().unwrap_or("default");
        let auth = if provider.api_key_keyring {
            "keyring"
        } else if let Some(var) = &provider.api_key_env {
            var.as_str()
        } else {
            "none"
        };
        println!("{id}\t{endpoint}\tauth={auth}");
    }
    Ok(())
}

async fn test_provider(id: &str) -> Result<()> {
    let config = load_config_resolved_here()?;
    let target = target_for_saved(&config, id)?;
    let models = discover_target(target).await?;
    println!(
        "Provider '{id}' reachable ({} model(s) detected).",
        models.len()
    );
    Ok(())
}

pub async fn interactive_setup(project_root: &Path) -> Result<()> {
    let path = CoreBuilder::global_config_path()?;
    match path.symlink_metadata() {
        Ok(_) => {
            println!(
                "Configuration already exists at {}; use `nonius provider add` to add or update providers.",
                path.display()
            );
            crate::setup_cmd::write_env_example(project_root);
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(NoniusError::Config(format!(
                "failed to inspect {}: {error}",
                path.display()
            )));
        }
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(NoniusError::Config(
            "nonius setup needs an interactive terminal; use `nonius setup --model <id>` or `nonius provider add`".into(),
        ));
    }

    println!("Nonius setup");
    add(
        AddProviderArgs {
            provider: None,
            endpoint: None,
            id: None,
            model: None,
            key_stdin: false,
            key_env: None,
        },
        true,
    )
    .await?;
    crate::setup_cmd::write_env_example(project_root);
    Ok(())
}

async fn add(args: AddProviderArgs, append_template: bool) -> Result<()> {
    if args.key_stdin && args.key_env.is_some() {
        return Err(NoniusError::Config(
            "use either --key-stdin or --key-env, not both".into(),
        ));
    }
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();

    let preset = match args.provider.as_deref() {
        Some(value) => parse_preset(value)?,
        None if interactive => prompt_preset()?,
        None => {
            return Err(NoniusError::Config(
                "--provider is required when standard input is not a terminal".into(),
            ));
        }
    };

    let endpoint = match args.endpoint.clone() {
        Some(value) => Some(value),
        None if interactive => prompt_endpoint(preset)?,
        None if preset.is_custom() => {
            return Err(NoniusError::Config(
                "--endpoint is required for the custom provider".into(),
            ));
        }
        None => None,
    };

    let probe = AddProviderRequest {
        preset,
        endpoint: endpoint.clone(),
        id: args.id.clone(),
        credential: Credential::Existing,
    };
    let prepared = prepare_provider_here(&probe)?;

    let credential = resolve_credential(preset, &prepared.id, &args, interactive)?;
    let request = AddProviderRequest {
        preset,
        endpoint,
        id: args.id.clone(),
        credential,
    };

    let (model, metadata) = if let Some(model) = args.model.as_deref() {
        validate_model_id(model)?;
        (model.to_owned(), ModelMetadata::default())
    } else if !interactive {
        return Err(NoniusError::Config(
            "--model is required when standard input is not a terminal".into(),
        ));
    } else {
        choose_model_interactively(&request, &prepared.id).await?
    };

    let outcome = install_provider_here_with_metadata(&request, &model, &metadata, &KeyringStore)?;
    if append_template {
        if let Ok(global_path) = CoreBuilder::global_config_path() {
            append_setup_options(&global_path);
        }
    }

    println!("{}", render_summary(&outcome));
    if let Ok(global_path) = CoreBuilder::global_config_path() {
        println!("Saved configuration to {}.", global_path.display());
    }
    for warning in &outcome.warnings {
        eprintln!("Warning: {warning}");
    }
    Ok(())
}

pub(crate) fn parse_preset(value: &str) -> Result<Preset> {
    Preset::parse(value)
}

#[allow(dead_code)]
pub(crate) fn validate_unattended(
    preset: Preset,
    endpoint: Option<&str>,
    credential: Option<&Credential>,
    model: Option<&str>,
) -> Result<()> {
    if preset.is_custom() && endpoint.is_none_or(|value| value.trim().is_empty()) {
        return Err(NoniusError::Config(
            "--endpoint is required for the custom provider".into(),
        ));
    }
    if preset != Preset::Ollama && credential.is_none() {
        return Err(NoniusError::Config(
            "pass --key-stdin or --key-env <VAR> when running without a terminal".into(),
        ));
    }
    let Some(model) = model else {
        return Err(NoniusError::Config(
            "--model is required when running without a terminal".into(),
        ));
    };
    validate_model_id(model)
}

#[allow(dead_code)]
pub(crate) fn needs_discovery(args: &AddProviderArgs) -> bool {
    args.model.is_none()
}

pub(crate) fn render_summary(outcome: &AddProviderOutcome) -> String {
    let endpoint = outcome.base_url.as_deref().unwrap_or("default endpoint");
    let key_source = match &outcome.key_source {
        KeySource::Keyring => "keyring".to_owned(),
        KeySource::Environment(var) => format!("env:{var}"),
        KeySource::None => "none".to_owned(),
    };
    format!(
        "Configured provider '{}' ({endpoint}) with model '{}' (credentials: {key_source}).",
        outcome.provider_id, outcome.model
    )
}

fn resolve_credential(
    preset: Preset,
    provider_id: &str,
    args: &AddProviderArgs,
    interactive: bool,
) -> Result<Credential> {
    if let Some(variable) = &args.key_env {
        return Ok(Credential::Env(variable.clone()));
    }
    if args.key_stdin {
        let mut key = String::new();
        io::stdin().read_to_string(&mut key).map_err(|error| {
            NoniusError::Config(format!("failed to read API key from stdin: {error}"))
        })?;
        let key = key.trim().to_owned();
        if key.is_empty() {
            return Err(NoniusError::Config(
                "API key from --key-stdin is empty".into(),
            ));
        }
        return Ok(Credential::Key(key));
    }
    if preset == Preset::Ollama {
        return Ok(Credential::Existing);
    }
    if !interactive {
        return Err(NoniusError::Config(
            "pass --key-stdin or --key-env <VAR> when running without a terminal".into(),
        ));
    }
    if credentials::load(provider_id).is_ok_and(|key| key.is_some()) {
        println!("Using the API key already saved in the OS credential store.");
        return Ok(Credential::Existing);
    }
    if let Some(variable) = preset.env_var() {
        let env = local_environment()?;
        if env
            .get(variable)
            .is_some_and(|value| !value.trim().is_empty())
        {
            println!("Using {variable} from the environment.");
            return Ok(Credential::Env(variable.to_owned()));
        }
    }
    let key = rpassword::prompt_password("Enter your API key (hidden): ")
        .map_err(|error| NoniusError::Config(format!("failed to read API key: {error}")))?;
    let key = key.trim().to_owned();
    if key.is_empty() {
        return Err(NoniusError::Config("API key cannot be empty".into()));
    }
    Ok(Credential::Key(key))
}

async fn choose_model_interactively(
    request: &AddProviderRequest,
    provider_id: &str,
) -> Result<(String, ModelMetadata)> {
    let key = match &request.credential {
        Credential::Key(key) => Some(key.clone()),
        Credential::Env(variable) => {
            let env = local_environment()?;
            let value = env
                .get(variable)
                .filter(|value| !value.trim().is_empty())
                .cloned()
                .ok_or_else(|| {
                    NoniusError::Config(format!(
                        "environment variable '{variable}' is not set or empty"
                    ))
                })?;
            Some(value)
        }
        Credential::Existing if request.preset == Preset::Ollama => None,
        Credential::Existing => credentials::load(provider_id)?,
    };

    print!("Detecting models…");
    let _ = io::stdout().flush();
    let target = target_for_request(request, key);
    let detected = discover_target_details(target).await;
    println!();

    match detected {
        Ok(models) if !models.is_empty() => select_from_detected(&models, request.preset),
        Ok(_) => {
            println!("The endpoint returned no chat models; enter a model ID manually.");
            Ok((
                prompt_manual_model(request.preset)?,
                ModelMetadata::default(),
            ))
        }
        Err(error) => {
            eprintln!("Model detection failed: {error}");
            Ok((
                prompt_manual_model(request.preset)?,
                ModelMetadata::default(),
            ))
        }
    }
}

fn select_from_detected(
    models: &[DiscoveredModel],
    preset: Preset,
) -> Result<(String, ModelMetadata)> {
    let shown = &models[..models.len().min(MAX_DISPLAYED_MODELS)];
    println!("Available models:");
    for (index, model) in shown.iter().enumerate() {
        println!("  {}) {}", index + 1, model.id);
    }
    if models.len() > shown.len() {
        println!("  (showing first {} of {})", shown.len(), models.len());
    }
    loop {
        let input = prompt(&format!(
            "Model [1-{}, Enter for 1, m for manual]: ",
            shown.len()
        ))?;
        if input.is_empty() {
            return Ok((shown[0].id.clone(), metadata_from_discovered(&shown[0])));
        }
        if input.eq_ignore_ascii_case("m") {
            return Ok((prompt_manual_model(preset)?, ModelMetadata::default()));
        }
        if let Ok(index) = input.parse::<usize>() {
            if let Some(selected) = index.checked_sub(1).and_then(|idx| shown.get(idx)) {
                validate_model_id(&selected.id)?;
                return Ok((selected.id.clone(), metadata_from_discovered(selected)));
            }
        }
        println!("Enter a number between 1 and {}, or 'm'.", shown.len());
    }
}

fn prompt_manual_model(preset: Preset) -> Result<String> {
    loop {
        let label = match preset.default_model() {
            Some(default) => format!("Model ID [{default}]: "),
            None => "Model ID: ".into(),
        };
        let entered = prompt(&label)?;
        let model = if entered.is_empty() {
            preset.default_model().map_or(entered, str::to_owned)
        } else {
            entered
        };
        if validate_model_id(&model).is_ok() {
            return Ok(model);
        }
        println!("Enter a model ID using letters, digits, '.', '-', '_', ':', or '/'.");
    }
}

fn prompt_preset() -> Result<Preset> {
    println!("Choose your model provider:");
    for (index, preset) in PRESETS.iter().enumerate() {
        println!("  {}) {}", index + 1, preset.label());
    }
    loop {
        let selection = prompt(&format!("Provider [1-{}, q to cancel]: ", PRESETS.len()))?;
        if selection.eq_ignore_ascii_case("q") {
            return Err(NoniusError::Cancelled);
        }
        if let Some(preset) = selection
            .parse::<usize>()
            .ok()
            .and_then(|idx| idx.checked_sub(1))
            .and_then(|idx| PRESETS.get(idx).copied())
        {
            return Ok(preset);
        }
        println!("Enter a number from the list.");
    }
}

fn prompt_endpoint(preset: Preset) -> Result<Option<String>> {
    if preset.is_custom() {
        loop {
            let input = prompt("Endpoint URL (e.g. https://api.example.com/v1): ")?;
            if input.is_empty() {
                println!("An endpoint URL is required for custom providers.");
                continue;
            }
            match chat_base(preset, Some(&input)) {
                Ok(_) => return Ok(Some(input)),
                Err(error) => println!("{error}"),
            }
        }
    }
    let default = preset.default_endpoint();
    loop {
        let input = prompt(&format!("Endpoint [{default}]: "))?;
        if input.is_empty() {
            return Ok(None);
        }
        match chat_base(preset, Some(&input)) {
            Ok(_) => return Ok(Some(input)),
            Err(error) => println!("{error}"),
        }
    }
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout()
        .flush()
        .map_err(|_| NoniusError::Config("failed to display the prompt".into()))?;
    let mut line = String::new();
    if io::stdin()
        .read_line(&mut line)
        .map_err(|_| NoniusError::Config("failed to read input".into()))?
        == 0
    {
        return Err(NoniusError::Cancelled);
    }
    Ok(line.trim().to_owned())
}

fn append_setup_options(path: &Path) {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let needs_newline = !existing.is_empty() && !existing.ends_with('\n');
    let mut file = match OpenOptions::new().append(true).open(path) {
        Ok(file) => file,
        Err(error) => {
            eprintln!(
                "Warning: could not append options to {}: {error}",
                path.display()
            );
            return;
        }
    };
    let prefix = if needs_newline { "\n" } else { "" };
    if let Err(error) = write!(file, "{prefix}{}", crate::setup_cmd::OPTIONS_TEMPLATE) {
        eprintln!(
            "Warning: could not append options to {}: {error}",
            path.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_presets() {
        assert!(parse_preset("nope").is_err());
        assert_eq!(parse_preset("openai").unwrap(), Preset::OpenAi);
        assert_eq!(parse_preset("custom").unwrap(), Preset::Custom);
    }

    #[test]
    fn requires_endpoint_for_custom_preset() {
        let error = validate_unattended(
            Preset::Custom,
            None,
            Some(&Credential::Key("k".into())),
            Some("m"),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("endpoint"), "{error}");
    }

    #[test]
    fn requires_a_credential_source_without_a_terminal() {
        let error = validate_unattended(Preset::OpenAi, None, None, Some("gpt-4o"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("--key-stdin"), "{error}");
        assert!(error.contains("--key-env"), "{error}");
    }

    #[test]
    fn allows_ollama_without_a_credential() {
        assert!(validate_unattended(Preset::Ollama, None, None, Some("llama3.2")).is_ok());
    }

    #[test]
    fn requires_a_model_without_a_terminal() {
        let error = validate_unattended(
            Preset::OpenAi,
            None,
            Some(&Credential::Key("k".into())),
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("--model"), "{error}");
    }

    #[test]
    fn skips_discovery_when_a_model_flag_is_present() {
        let with_model = AddProviderArgs {
            provider: Some("openai".into()),
            endpoint: None,
            id: None,
            model: Some("gpt-4o".into()),
            key_stdin: true,
            key_env: None,
        };
        assert!(!needs_discovery(&with_model));
        let without_model = AddProviderArgs {
            model: None,
            ..with_model
        };
        assert!(needs_discovery(&without_model));
    }

    #[test]
    fn summary_names_provider_model_endpoint_and_key_source() {
        let outcome = AddProviderOutcome {
            provider_id: "custom-api-example-com".into(),
            base_url: Some("https://api.example.com/v1".into()),
            model: "qwen-2.5".into(),
            key_source: KeySource::Keyring,
            warnings: Vec::new(),
        };
        let summary = render_summary(&outcome);
        assert!(summary.contains("custom-api-example-com"), "{summary}");
        assert!(summary.contains("qwen-2.5"), "{summary}");
        assert!(summary.contains("https://api.example.com/v1"), "{summary}");
        assert!(summary.contains("keyring"), "{summary}");
    }
}
