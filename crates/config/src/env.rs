//! Read `.env` files without modifying the process environment.

use nonius_protocol::{NoniusError, Result};
use std::collections::BTreeMap;

pub type Environment = BTreeMap<String, String>;

/// Read environment key-value pairs from `.env` text; the first declaration wins.
pub fn parse_dotenv(source: &str) -> Result<Environment> {
    let mut variables = Environment::new();
    for (index, entry) in dotenvy::from_read_iter(source.as_bytes()).enumerate() {
        let (key, value) = entry.map_err(|_| {
            NoniusError::Config(format!("invalid .env format at entry {}", index + 1))
        })?;
        variables.entry(key).or_insert(value);
    }
    Ok(variables)
}

/// Merge `.env` values with the process environment; process values take precedence.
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
            "OPENAI_API_KEY='from dotenv'\nNONIUS_MODEL=small\nDUPLICATE=first\nDUPLICATE=last\n",
        )
        .unwrap();
        let process = Environment::from([
            ("OPENAI_API_KEY".into(), "from process".into()),
            ("NONIUS_PROFILE".into(), "work".into()),
        ]);
        let merged = merge(dotenv, &process);

        assert_eq!(
            merged.get("OPENAI_API_KEY").map(String::as_str),
            Some("from process")
        );
        assert_eq!(
            merged.get("NONIUS_MODEL").map(String::as_str),
            Some("small")
        );
        assert_eq!(
            merged.get("NONIUS_PROFILE").map(String::as_str),
            Some("work")
        );
        assert_eq!(merged.get("DUPLICATE").map(String::as_str), Some("first"));
    }

    #[test]
    fn rejects_invalid_dotenv_instead_of_ignoring_it() {
        let error = parse_dotenv("=secret-value\n").unwrap_err();
        assert!(error.to_string().contains("entry 1"));
        assert!(!error.to_string().contains("secret-value"));
    }
}
