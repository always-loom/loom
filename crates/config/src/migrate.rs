//! Migrasi versi berkas konfigurasi TOML.

use loom_protocol::{LoomError, Result};
use toml::Value;

pub const CURRENT_CONFIG_VERSION: u32 = 1;

/// Memigrasikan konfigurasi lama ke versi yang didukung saat ini.
///
/// Berkas tanpa `version` dianggap versi 0 dan dinaikkan ke versi pertama.
pub fn migrate(config: &mut Value) -> Result<u32> {
    let Some(table) = config.as_table_mut() else {
        return Err(LoomError::Config(
            "konfigurasi TOML harus berupa tabel di tingkat teratas".into(),
        ));
    };

    let mut version = match table.get("version") {
        None => 0,
        Some(Value::Integer(version)) => u32::try_from(*version).map_err(|_| {
            LoomError::Config("versi konfigurasi harus bilangan bulat non-negatif".into())
        })?,
        Some(_) => {
            return Err(LoomError::Config(
                "versi konfigurasi harus berupa bilangan bulat".into(),
            ))
        }
    };

    if version > CURRENT_CONFIG_VERSION {
        return Err(LoomError::Config(format!(
            "konfigurasi versi {version} lebih baru daripada versi yang didukung ({CURRENT_CONFIG_VERSION}); perbarui Loom"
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
                return Err(LoomError::Config(format!(
                    "tidak ada migrasi konfigurasi dari versi {version}"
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
            .contains("lebih baru"));

        let mut invalid: Value = toml::from_str("version = 'one'\n").unwrap();
        assert!(migrate(&mut invalid)
            .unwrap_err()
            .to_string()
            .contains("bilangan bulat"));
    }
}
