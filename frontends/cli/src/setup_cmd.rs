//! Create initial project configuration for a local Ollama model.
use loom_protocol::{LoomError, Result};
use std::{fs::OpenOptions, io::Write, path::Path};

pub fn run(root: &Path, model: &str) -> Result<()> {
    if model.is_empty()
        || !model.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':' | b'/')
        })
    {
        return Err(LoomError::Config("invalid Ollama model ID".into()));
    }
    let output = format!(
        "version = 1\ndefault_model = \"{model}\"\n\n[providers.ollama]\n\n[models.\"{model}\"]\nprovider = \"ollama\"\n"
    );
    let path = root.join("loom.toml");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            LoomError::Config(format!("failed to create {}: {error}", path.display()))
        })?;
    if let Err(error) = file.write_all(output.as_bytes()) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(LoomError::Config(format!(
            "failed to save configuration: {error}"
        )));
    }
    println!(
        "Created configuration at {} for model {model}.",
        path.display()
    );
    Ok(())
}
