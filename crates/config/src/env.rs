//! Pembacaan berkas `.env` tanpa mengubah environment proses.

use loom_protocol::{LoomError, Result};
use std::collections::BTreeMap;

pub type Environment = BTreeMap<String, String>;

/// Membaca pasangan environment dari teks `.env`; deklarasi pertama menang.
pub fn parse_dotenv(source: &str) -> Result<Environment> {
    let mut variables = Environment::new();
    for (index, entry) in dotenvy::from_read_iter(source.as_bytes()).enumerate() {
        let (key, value) = entry.map_err(|_| {
            LoomError::Config(format!("format .env tidak valid pada entri {}", index + 1))
        })?;
        variables.entry(key).or_insert(value);
    }
    Ok(variables)
}

/// Menggabungkan `.env` dan environment proses; environment proses menang.
pub fn merge(dotenv: Environment, process: &Environment) -> Environment {
    let mut merged = dotenv;
    merged.extend(
        process
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dotenv_values_and_process_environment_wins() {
        let dotenv = parse_dotenv(
            "OPENAI_API_KEY='from dotenv'\nLOOM_MODEL=small\nDUPLICATE=first\nDUPLICATE=last\n",
        )
        .unwrap();
        let process = Environment::from([
            ("OPENAI_API_KEY".into(), "from process".into()),
            ("LOOM_PROFILE".into(), "work".into()),
        ]);
        let merged = merge(dotenv, &process);

        assert_eq!(
            merged.get("OPENAI_API_KEY").map(String::as_str),
            Some("from process")
        );
        assert_eq!(merged.get("LOOM_MODEL").map(String::as_str), Some("small"));
        assert_eq!(merged.get("LOOM_PROFILE").map(String::as_str), Some("work"));
        assert_eq!(merged.get("DUPLICATE").map(String::as_str), Some("first"));
    }

    #[test]
    fn rejects_invalid_dotenv_instead_of_ignoring_it() {
        let error = parse_dotenv("=secret-value\n").unwrap_err();
        assert!(error.to_string().contains("entri 1"));
        assert!(!error.to_string().contains("secret-value"));
    }
}
