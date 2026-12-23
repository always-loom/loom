//! Migrate TOML configuration file versions.

use nonius_protocol::{NoniusError, Result};
use toml::Value;

pub const CURRENT_CONFIG_VERSION: u32 = 1;

/// Migrate an older configuration to the currently supported version.
///
/// Files without `version` are treated as version 0 and upgraded to the first version.
pub fn migrate(config: &mut Value) -> Result<u32> {
    let Some(table) = config.as_table_mut() else {
        return Err(NoniusError::Config(
            "TOML configuration must be a top-level table".into(),
        ));
    };

    let mut version = match table.get("version") {
        None => 0,
        Some(Value::Integer(version)) => u32::try_from(*version).map_err(|_| {
            NoniusError::Config("configuration version must be a non-negative integer".into())
        })?,
        Some(_) => {
            return Err(NoniusError::Config(
                "configuration version must be an integer".into(),
            ))
        }
    };

    if version > CURRENT_CONFIG_VERSION {
        return Err(NoniusError::Config(format!(
            "configuration version {version} is newer than the supported version ({CURRENT_CONFIG_VERSION}); update Nonius"
        )));
    }

    while version < CURRENT_CONFIG_VERSION {
        match version {
            0 => {
                table.insert(
                    "version".into(),
                    Value::Integer(i64::from(CURRENT_CONFIG_VERSION)),
                );
                version = CURRENT_CONFIG_VERSION;
            }
            _ => {
                return Err(NoniusError::Config(format!(
                    "no configuration migration exists from version {version}"
                )))
            }
        }
    }

    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_configuration_without_a_version() {
        let mut config: Value = toml::from_str("default_model = 'model-x'\n").unwrap();

        assert_eq!(migrate(&mut config).unwrap(), CURRENT_CONFIG_VERSION);
        assert_eq!(
            config.get("version").and_then(Value::as_integer),
            Some(i64::from(CURRENT_CONFIG_VERSION))
        );
    }

    #[test]
    fn rejects_future_and_invalid_configuration_versions() {
        let mut future: Value = toml::from_str("version = 2\n").unwrap();
        assert!(migrate(&mut future)
            .unwrap_err()
            .to_string()
            .contains("newer"));

        let mut invalid: Value = toml::from_str("version = 'one'\n").unwrap();
        assert!(migrate(&mut invalid)
            .unwrap_err()
            .to_string()
            .contains("integer"));
    }
}
