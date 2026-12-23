//! Resolve configured API keys from the environment and keyring.
use nonius_config::Config;
use nonius_protocol::Result;

pub fn resolve_keyring(config: &mut Config) -> Result<()> {
    resolve_with(config, super::keyring::load)
}

/// Populate provider keys marked `api_key_keyring` using the injected loader.
///
/// Report loader failures only for the active provider; leave other providers
/// without a key.
pub fn resolve_with(
    config: &mut Config,
    load: impl Fn(&str) -> Result<Option<String>>,
) -> Result<()> {
    for (id, provider) in &mut config.providers {
        if provider.api_key_keyring && provider.api_key().is_none() {
            match load(id) {
                Ok(key) => provider.set_resolved_keyring_key(key),
                Err(error) if config.active_provider.as_ref() == Some(id) => return Err(error),
                Err(_) => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nonius_config::ProviderConfig;
    use nonius_protocol::NoniusError;

    #[test]
    fn lookup_is_opt_in_and_preserves_existing_credentials() {
        let mut config = Config::default();
        config
            .providers
            .insert("disabled".into(), ProviderConfig::default());
        let mut existing = ProviderConfig::default();
        existing.api_key_keyring = true;
        existing.set_resolved_keyring_key(Some("from-environment".into()));
        config.providers.insert("existing".into(), existing);
        let mut enabled = ProviderConfig::default();
        enabled.api_key_keyring = true;
        config.providers.insert("enabled".into(), enabled);

        resolve_with(&mut config, |name| {
            assert_eq!(name, "enabled");
            Ok(Some("from-keyring".into()))
        })
        .unwrap();
        assert_eq!(
            config.providers["existing"].api_key(),
            Some("from-environment")
        );
        assert_eq!(config.providers["enabled"].api_key(), Some("from-keyring"));
        assert!(config.providers["disabled"].api_key().is_none());
    }

    #[test]
    fn reports_unavailable_keyring_for_the_active_provider() {
        let mut config = Config::default();
        let mut provider = ProviderConfig::default();
        provider.api_key_keyring = true;
        config.providers.insert("configured".into(), provider);
        fn offline(_: &str) -> Result<Option<String>> {
            Err(NoniusError::Config("keyring offline".into()))
        }
        assert!(resolve_with(&mut config, offline).is_ok());
        config.active_provider = Some("configured".into());
        assert!(resolve_with(&mut config, offline).is_err());
    }
}
