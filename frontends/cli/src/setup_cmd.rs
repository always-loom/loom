//! Initial Ollama project configuration and `.env.example` template.

use nonius_core::provider_setup::validate_model_id;
use nonius_protocol::{NoniusError, Result};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

pub(crate) const OPTIONS_TEMPLATE: &str = include_str!("../templates/setup-options.toml");
const ENV_TEMPLATE: &str = include_str!("../templates/setup.env.example");

fn render_ollama_config(model: &str) -> String {
    format!(
        "# Commented options use their defaults. Uncomment options you want to change.\n\nversion = 1\ndefault_model = \"{model}\"\n# active_profile = \"work\"\n\n[providers.ollama]\n# base_url = \"http://localhost:11434/v1\"\n# prompt_cache = false\n\n[models.\"{model}\"]\nprovider = \"ollama\"\n{OPTIONS_TEMPLATE}"
    )
}

pub fn project_ollama(root: &Path, model: &str) -> Result<()> {
    validate_model_id(model)?;
    write_config(&root.join("nonius.toml"), &render_ollama_config(model))?;
    write_env_example(root);
    Ok(())
}

fn write_config(path: &Path, output: &str) -> Result<()> {
    write_new_file(path, output).map_err(|error| {
        NoniusError::Config(format!("failed to write {}: {error}", path.display()))
    })?;
    println!("Created configuration at {}.", path.display());
    Ok(())
}

pub(crate) fn write_env_example(root: &Path) {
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
    fn ollama_setup_accepts_tags_and_rejects_toml_delimiters() {
        assert!(validate_model_id("namespace/model:latest").is_ok());
        assert!(validate_model_id("model\"\n[providers.other]").is_err());
        let local_config = render_ollama_config("model:latest");
        assert!(!local_config.lines().any(|line| line.starts_with("api_key")));
    }

    #[test]
    fn setup_preserves_existing_project_files() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        fs::write(root.join(".env.example"), "# Project-specific template").unwrap();
        fs::write(root.join(".env"), "# Project configuration").unwrap();

        project_ollama(root, "local:latest").unwrap();
        let config = fs::read_to_string(root.join("nonius.toml")).unwrap();
        assert!(project_ollama(root, "another-model").is_err());

        assert_eq!(
            fs::read_to_string(root.join("nonius.toml")).unwrap(),
            config
        );
        assert_eq!(
            fs::read_to_string(root.join(".env")).unwrap(),
            "# Project configuration"
        );
        assert_eq!(
            fs::read_to_string(root.join(".env.example")).unwrap(),
            "# Project-specific template"
        );
    }
}
