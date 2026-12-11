//! Tulis ulang config TOML sambil mempertahankan komentar dan urutan pengguna.
//!
//! Semua perubahan direncanakan di memori lebih dulu; pemanggil yang memvalidasi
//! hasilnya lalu menyimpannya lewat [`write_atomic`].

use crate::migrate::CURRENT_CONFIG_VERSION;
use crate::McpServerConfig;
use loom_protocol::{LoomError, Result};
use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use toml_edit::{DocumentMut, Item, Key, Table, Value};

/// Sumber kredensial yang ditulis ke `[providers.<id>]`.
pub enum CredentialFields<'a> {
    /// Provider tanpa key, mis. Ollama; kedua field kredensial dihapus.
    None,
    /// Key disimpan di OS keyring.
    Keyring,
    /// Key dibaca dari variabel environment dengan nama ini.
    Environment(&'a str),
}

/// Metadata opsional model yang terdeteksi saat setup/tambah model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelMetadata {
    pub context_window: Option<u32>,
    pub max_output: Option<u32>,
    pub supports_images: Option<bool>,
    pub supports_pdf: Option<bool>,
    pub supports_tools: Option<bool>,
}

/// Tambahkan server MCP tanpa menimpa nama server yang sudah ada.
pub fn apply_mcp_servers(
    source: Option<&str>,
    servers: &std::collections::BTreeMap<String, McpServerConfig>,
) -> Result<String> {
    let mut document = match source {
        Some(source) => parse(source)?,
        None => {
            let mut document = DocumentMut::new();
            document
                .as_table_mut()
                .insert("version", value(i64::from(CURRENT_CONFIG_VERSION)));
            document
        }
    };
    let imported_source = toml::to_string(&ImportedMcp {
        mcp: ImportedMcpSection {
            servers: servers.clone(),
        },
    })
    .map_err(|error| LoomError::Config(format!("could not encode MCP settings: {error}")))?;
    let imported: DocumentMut = imported_source
        .parse()
        .map_err(|error| LoomError::Config(format!("could not encode MCP settings: {error}")))?;
    let imported_servers = imported
        .get("mcp")
        .and_then(Item::as_table)
        .and_then(|mcp| mcp.get("servers"))
        .and_then(Item::as_table)
        .cloned()
        .ok_or_else(|| LoomError::Internal("encoded MCP servers were not a table".into()))?;

    let mcp = section_entry(document.as_table_mut(), "mcp")?;
    let current = table_entry(mcp, "servers", "mcp")?;
    for (name, server) in imported_servers {
        if current.contains_key(&name) {
            return Err(LoomError::Config(format!(
                "MCP server '{name}' already exists; remove or rename it before import"
            )));
        }
        current.insert(&name, server);
    }
    Ok(document.to_string())
}

#[derive(serde::Serialize)]
struct ImportedMcp {
    mcp: ImportedMcpSection,
}

#[derive(serde::Serialize)]
struct ImportedMcpSection {
    servers: std::collections::BTreeMap<String, McpServerConfig>,
}

/// Perubahan provider yang direncanakan untuk satu file config.
pub struct ProviderUpdate<'a> {
    pub id: &'a str,
    pub base_url: Option<&'a str>,
    pub protocol: Option<&'a str>,
    pub credential: CredentialFields<'a>,
    pub model: &'a str,
}

/// Terapkan provider, model pertama, dan `default_model` ke dokumen TOML.
///
/// `None` membuat dokumen baru; `Some` mempertahankan komentar, urutan, dan tabel
/// lain yang sudah ada.
pub fn apply_provider(source: Option<&str>, update: &ProviderUpdate<'_>) -> Result<String> {
    apply_provider_with_metadata(source, update, &ModelMetadata::default())
}

/// Varian [`apply_provider`] yang juga mengisi metadata model bila tersedia.
pub fn apply_provider_with_metadata(
    source: Option<&str>,
    update: &ProviderUpdate<'_>,
    metadata: &ModelMetadata,
) -> Result<String> {
    let mut document = match source {
        Some(source) => parse(source)?,
        None => {
            let mut document = DocumentMut::new();
            document
                .as_table_mut()
                .insert("version", value(i64::from(CURRENT_CONFIG_VERSION)));
            document
        }
    };

    document
        .as_table_mut()
        .insert("default_model", value(update.model));

    let providers = section_entry(document.as_table_mut(), "providers")?;
    let provider = table_entry(providers, update.id, "providers")?;
    if let Some(base_url) = update.base_url {
        match provider.get("base_url").and_then(Item::as_str) {
            Some(existing) if existing.trim_end_matches('/') != base_url.trim_end_matches('/') => {
                return Err(LoomError::Config(format!(
                    "provider '{}' is already configured with a different base_url; choose another --id or update the existing provider",
                    update.id
                )))
            }
            Some(_) => {}
            None => {
                provider.insert("base_url", value(base_url));
            }
        }
    }
    if let Some(protocol) = update.protocol {
        provider.insert("protocol", value(protocol));
    }

    match update.credential {
        CredentialFields::Keyring => {
            provider.remove("api_key_env");
            provider.insert("api_key_keyring", value(true));
        }
        CredentialFields::Environment(variable) => {
            provider.remove("api_key_keyring");
            provider.insert("api_key_env", value(variable));
        }
        CredentialFields::None => {
            provider.remove("api_key_env");
            provider.remove("api_key_keyring");
        }
    }

    let models = section_entry(document.as_table_mut(), "models")?;
    match models.get_mut(update.model) {
        Some(item) => require_model_owner(item, update.id, update.model)?,
        None => insert_model(models, update.id, update.model, metadata),
    }

    Ok(document.to_string())
}

/// Tambahkan `[models."<model>"]` tanpa mengubah `default_model`.
pub fn apply_model(source: &str, provider: &str, model: &str) -> Result<String> {
    apply_model_with_metadata(source, provider, model, &ModelMetadata::default())
}

/// Varian [`apply_model`] yang juga mengisi metadata model bila tersedia.
pub fn apply_model_with_metadata(
    source: &str,
    provider: &str,
    model: &str,
    metadata: &ModelMetadata,
) -> Result<String> {
    let mut document = parse(source)?;
    if let Some(models) = document.as_table_mut().get_mut("models") {
        let models = models
            .as_table_mut()
            .ok_or_else(|| LoomError::Config("[models] must be a table".into()))?;
        if let Some(existing) = models.get_mut(model) {
            // Model milik provider yang sama dipakai ulang apa adanya agar
            // metadata pengguna tidak tertimpa.
            require_model_owner(existing, provider, model)?;
            return Ok(source.to_string());
        }
    }

    let models = section_entry(document.as_table_mut(), "models")?;
    insert_model(models, provider, model, metadata);
    Ok(document.to_string())
}

/// Hapus `[providers.<provider_id>]` beserta model yang merujuknya dari dokumen.
pub fn remove_provider(source: &str, provider_id: &str) -> Result<String> {
    let mut document = parse(source)?;
    let removed = document
        .as_table_mut()
        .get_mut("providers")
        .and_then(Item::as_table_mut)
        .and_then(|providers| providers.remove(provider_id))
        .is_some();
    if !removed {
        return Err(LoomError::Config(format!(
            "provider '{provider_id}' was not found in this configuration file"
        )));
    }
    let mut removed_models = Vec::new();
    if let Some(models) = document
        .as_table_mut()
        .get_mut("models")
        .and_then(Item::as_table_mut)
    {
        let keys: Vec<String> = models
            .iter()
            .filter_map(|(key, item)| {
                let owner = item.as_table()?.get("provider")?.as_str()?;
                (owner == provider_id).then(|| key.to_owned())
            })
            .collect();
        for key in keys {
            models.remove(&key);
            removed_models.push(key);
        }
    }
    if document
        .as_table()
        .get("default_model")
        .and_then(Item::as_str)
        .is_some_and(|default| removed_models.iter().any(|model| model == default))
    {
        document.as_table_mut().remove("default_model");
    }
    Ok(document.to_string())
}

/// Hapus `[models."<model>"]` dari dokumen; kosongkan `default_model` bila menunjuk model itu.
pub fn remove_model(source: &str, model: &str) -> Result<String> {
    let mut document = parse(source)?;
    let removed = document
        .as_table_mut()
        .get_mut("models")
        .and_then(Item::as_table_mut)
        .and_then(|models| models.remove(model))
        .is_some();
    if !removed {
        return Err(LoomError::Config(format!(
            "model '{model}' was not found in this configuration file"
        )));
    }
    if document
        .as_table()
        .get("default_model")
        .and_then(Item::as_str)
        == Some(model)
    {
        document.as_table_mut().remove("default_model");
    }
    Ok(document.to_string())
}

/// Atur `default_model` pada dokumen TOML.
pub fn set_default_model(source: Option<&str>, model: &str) -> Result<String> {
    let mut document = match source {
        Some(source) => parse(source)?,
        None => {
            let mut document = DocumentMut::new();
            document
                .as_table_mut()
                .insert("version", value(i64::from(CURRENT_CONFIG_VERSION)));
            document
        }
    };
    document
        .as_table_mut()
        .insert("default_model", value(model));
    Ok(document.to_string())
}

/// True bila config mendefinisikan `[providers.<provider_id>]`.
///
/// Config yang tidak bisa diparse dianggap tidak mendefinisikan provider.
pub fn defines_provider(source: &str, provider_id: &str) -> bool {
    let Ok(document) = source.parse::<DocumentMut>() else {
        return false;
    };
    document
        .as_table()
        .get("providers")
        .and_then(Item::as_table)
        .is_some_and(|providers| providers.contains_key(provider_id))
}

/// Tulis `contents` ke `path` lewat file sementara dan `rename`.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            ErrorKind::InvalidInput,
            format!("configuration path '{}' has no file name", path.display()),
        )
    })?;
    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let temp_path = path.with_file_name(format!(
        "{}.tmp-{}-{id}",
        file_name.to_string_lossy(),
        std::process::id()
    ));
    fs::write(&temp_path, contents)?;

    #[cfg(windows)]
    {
        if let Err(error) = fs::rename(&temp_path, path) {
            // Windows menolak rename menimpa file yang sudah ada.
            let replaceable = matches!(
                error.kind(),
                ErrorKind::AlreadyExists | ErrorKind::PermissionDenied
            );
            let retry = if replaceable && path.exists() {
                fs::remove_file(path).and_then(|()| fs::rename(&temp_path, path))
            } else {
                Err(error)
            };
            if let Err(retry) = retry {
                let _ = fs::remove_file(&temp_path);
                return Err(retry);
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        if let Err(error) = fs::rename(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        Ok(())
    }
}

fn parse(source: &str) -> Result<DocumentMut> {
    source
        .parse::<DocumentMut>()
        .map_err(|error| LoomError::Config(format!("configuration is not valid TOML: {error}")))
}

/// Ambil atau buat tabel section (`providers`/`models`) yang tidak ditulis sebagai
/// header sendiri; entri di dalamnya yang menjadi tabel eksplisit.
fn section_entry<'a>(table: &'a mut Table, key: &str) -> Result<&'a mut Table> {
    if !table.contains_key(key) {
        let mut section = Table::new();
        section.set_implicit(true);
        table.insert(key, Item::Table(section));
    }
    table
        .get_mut(key)
        .and_then(Item::as_table_mut)
        .ok_or_else(|| LoomError::Config(format!("[{key}] must be a table")))
}

/// Ambil atau buat tabel `key` tanpa memperlakukan titik sebagai pemisah path.
fn table_entry<'a>(table: &'a mut Table, key: &str, section: &str) -> Result<&'a mut Table> {
    table
        .entry(key)
        .or_insert(Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| LoomError::Config(format!("[{section}].{key} must be a table")))
}

fn require_model_owner(item: &mut Item, provider: &str, model: &str) -> Result<()> {
    let entry = item
        .as_table_mut()
        .ok_or_else(|| LoomError::Config(format!("[models.\"{model}\"] must be a table")))?;
    let Some(owner) = entry.get("provider").and_then(Item::as_str) else {
        return Err(LoomError::Config(format!(
            "model '{model}' is already registered without a provider; choose another model"
        )));
    };
    if owner != provider {
        return Err(LoomError::Config(format!(
            "model '{model}' is already registered for provider '{owner}'; choose another model"
        )));
    }
    Ok(())
}

fn insert_model(models: &mut Table, provider: &str, model: &str, metadata: &ModelMetadata) {
    let mut entry = Table::new();
    entry.insert("provider", value(provider));
    if let Some(context_window) = metadata.context_window {
        entry.insert("context_window", value(i64::from(context_window)));
    }
    if let Some(max_output) = metadata.max_output {
        entry.insert("max_output", value(i64::from(max_output)));
    }
    if let Some(supports_images) = metadata.supports_images {
        entry.insert("supports_images", value(supports_images));
    }
    if let Some(supports_pdf) = metadata.supports_pdf {
        entry.insert("supports_pdf", value(supports_pdf));
    }
    if let Some(supports_tools) = metadata.supports_tools {
        entry.insert("supports_tools", value(supports_tools));
    }
    models.insert_formatted(&quoted_key(model), Item::Table(entry));
}

/// Kunci model selalu ditulis dengan tanda kutip agar ID bertitik tetap satu kunci.
fn quoted_key(value: &str) -> Key {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    match Key::parse(&format!("\"{escaped}\"")) {
        Ok(mut keys) if keys.len() == 1 => keys.remove(0),
        _ => Key::new(value),
    }
}

fn value<T: Into<Value>>(value: T) -> Item {
    Item::Value(value.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("loom-config-update-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn provider_update<'a>(
        id: &'a str,
        base_url: Option<&'a str>,
        model: &'a str,
    ) -> ProviderUpdate<'a> {
        ProviderUpdate {
            id,
            base_url,
            protocol: None,
            credential: CredentialFields::Keyring,
            model,
        }
    }

    #[test]
    fn creates_a_minimal_document_for_a_new_file() {
        let output = apply_provider(
            None,
            &provider_update(
                "custom-api-example-com",
                Some("https://api.example.com/v1"),
                "m",
            ),
        )
        .unwrap();
        assert!(output.contains("version = 1"), "{output}");
        assert!(output.contains("default_model = \"m\""), "{output}");
        assert!(
            output.contains("[providers.custom-api-example-com]"),
            "{output}"
        );
        assert!(output.contains("api_key_keyring = true"), "{output}");
        assert!(output.contains("[models.\"m\"]"), "{output}");
        assert!(
            output.contains("provider = \"custom-api-example-com\""),
            "{output}"
        );
        assert!(
            output.contains("base_url = \"https://api.example.com/v1\""),
            "{output}"
        );
    }

    #[test]
    fn applies_imported_mcp_servers_without_overwriting_existing_tables() {
        let servers = crate::external_mcp::parse(
            r#"{"mcpServers":{"local":{"command":"npx","args":["server"]}}}"#,
        )
        .unwrap();
        let updated = apply_mcp_servers(
            Some("version = 1\n\n# keep this\n[providers.test]\nprotocol = \"openai\"\n"),
            &servers,
        )
        .unwrap();
        assert!(updated.contains("# keep this"));
        assert!(updated.contains("[mcp.servers.local]"));
        assert!(updated.contains("command = \"npx\""));
        assert!(apply_mcp_servers(Some(&updated), &servers).is_err());
    }

    #[test]
    fn preserves_comments_and_unrelated_tables() {
        let source =
            "# komentar pengguna\nversion = 1\ndefault_model = \"old\"\n\n[security]\naudit_log = false # tetap\n";
        let output =
            apply_provider(Some(source), &provider_update("openai", None, "new-model")).unwrap();
        assert!(output.contains("# komentar pengguna"), "{output}");
        assert!(output.contains("audit_log = false # tetap"), "{output}");
        assert!(output.contains("default_model = \"new-model\""), "{output}");
    }

    #[test]
    fn keyring_credential_removes_api_key_env() {
        let source =
            "version = 1\ndefault_model = \"old\"\n\n[providers.mine]\napi_key_env = \"OLD_KEY\"\n";
        let output = apply_provider(Some(source), &provider_update("mine", None, "new")).unwrap();
        assert!(output.contains("api_key_keyring = true"), "{output}");
        assert!(!output.contains("api_key_env"), "{output}");
    }

    #[test]
    fn environment_credential_removes_keyring_flag() {
        let source =
            "version = 1\ndefault_model = \"old\"\n\n[providers.mine]\napi_key_keyring = true\n";
        let mut update = provider_update("mine", None, "new");
        update.credential = CredentialFields::Environment("NEW_KEY");
        let output = apply_provider(Some(source), &update).unwrap();
        assert!(output.contains("api_key_env = \"NEW_KEY\""), "{output}");
        assert!(!output.contains("api_key_keyring"), "{output}");
    }

    #[test]
    fn no_credential_removes_both_key_fields() {
        let source = "version = 1\ndefault_model = \"old\"\n\n[providers.ollama]\napi_key_env = \"OLD_KEY\"\napi_key_keyring = true\n";
        let mut update = provider_update("ollama", None, "new");
        update.credential = CredentialFields::None;
        let output = apply_provider(Some(source), &update).unwrap();
        assert!(!output.contains("api_key_env"), "{output}");
        assert!(!output.contains("api_key_keyring"), "{output}");
    }

    #[test]
    fn rejects_a_model_owned_by_another_provider_in_the_same_document() {
        let source = "version = 1\ndefault_model = \"old\"\n\n[models.m]\nprovider = \"other\"\n";
        let error = apply_provider(Some(source), &provider_update("mine", None, "m")).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("model 'm'"), "{message}");
        assert!(message.contains("other"), "{message}");
    }

    #[test]
    fn apply_model_is_idempotent_and_preserves_metadata() {
        let source = "version = 1\ndefault_model = \"old\"\n\n[providers.mine]\n\n[models.m]\nprovider = \"mine\"\ncontext_window = 4096\n";
        let first = apply_model(source, "mine", "m").unwrap();
        let second = apply_model(&first, "mine", "m").unwrap();
        assert_eq!(first, second);
        assert!(second.contains("context_window = 4096"), "{second}");
        assert!(second.contains("default_model = \"old\""), "{second}");
    }

    #[test]
    fn apply_model_adds_a_model_without_changing_the_default() {
        let source = "version = 1\ndefault_model = \"old\"\n\n[providers.mine]\n";
        let output = apply_model(source, "mine", "gpt-4.1").unwrap();
        assert!(output.contains("[models.\"gpt-4.1\"]"), "{output}");
        assert!(output.contains("provider = \"mine\""), "{output}");
        assert!(output.contains("default_model = \"old\""), "{output}");
    }

    #[test]
    fn rejects_a_model_conflict_in_apply_model() {
        let source = "version = 1\n\n[models.m]\nprovider = \"other\"\n";
        let error = apply_model(source, "mine", "m").unwrap_err();
        assert!(error.to_string().contains("other"), "{error}");
    }

    #[test]
    fn handles_model_ids_and_provider_ids_with_dots() {
        let update = ProviderUpdate {
            id: "team.gateway",
            base_url: None,
            protocol: None,
            credential: CredentialFields::Keyring,
            model: "gpt-4.1",
        };
        let output = apply_provider(None, &update).unwrap();
        assert!(output.contains("[providers.\"team.gateway\"]"), "{output}");
        assert!(output.contains("[models.\"gpt-4.1\"]"), "{output}");
        assert_eq!(output.matches("gpt-4.1").count(), 2, "{output}");

        let output = apply_model("version = 1\n", "team.gateway", "gpt-4.1").unwrap();
        assert!(output.contains("[models.\"gpt-4.1\"]"), "{output}");
    }

    #[test]
    fn rejects_a_provider_with_a_different_base_url() {
        let source = "version = 1\ndefault_model = \"m\"\n\n[providers.mine]\nbase_url = \"https://old.example/v1\"\n\n[models.m]\nprovider = \"mine\"\n";
        let error = apply_provider(
            Some(source),
            &provider_update("mine", Some("https://new.example/v1"), "m"),
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("mine"), "{message}");
        assert!(message.contains("base_url"), "{message}");

        let output = apply_provider(
            Some(source),
            &provider_update("mine", Some("https://old.example/v1/"), "m"),
        )
        .unwrap();
        assert!(
            !output.contains("[providers.mine]base_url"),
            "provider entry ditulis ulang: {output}"
        );
    }

    #[test]
    fn keeps_the_existing_base_url_when_none_is_given() {
        let source = "version = 1\n\n[providers.mine]\nbase_url = \"https://old.example/v1\"\n";
        let output = apply_provider(Some(source), &provider_update("mine", None, "m")).unwrap();
        assert!(
            output.contains("base_url = \"https://old.example/v1\""),
            "{output}"
        );
    }

    #[test]
    fn defines_provider_checks_only_the_providers_table() {
        assert!(defines_provider("[providers.mine]\n", "mine"));
        assert!(!defines_provider("[providers.other]\n", "mine"));
        assert!(!defines_provider(
            "[models.mine]\nprovider = \"mine\"\n",
            "mine"
        ));
        assert!(!defines_provider("not toml", "mine"));
    }

    #[test]
    fn write_atomic_replaces_the_target_and_leaves_no_temp_file() {
        let temp = TempDir::new();
        let path = temp.0.join("nested").join("config.toml");

        write_atomic(&path, "version = 1\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "version = 1\n");

        write_atomic(&path, "version = 1\ndefault_model = \"m\"\n").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "version = 1\ndefault_model = \"m\"\n"
        );

        let entries = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1);
    }

    #[test]
    fn writes_model_metadata_and_handles_remove_and_default() {
        let metadata = ModelMetadata {
            context_window: Some(128_000),
            max_output: Some(8192),
            supports_images: Some(true),
            supports_pdf: Some(false),
            supports_tools: Some(true),
        };
        let written = apply_provider_with_metadata(
            None,
            &ProviderUpdate {
                id: "custom-gw",
                base_url: Some("https://gw.example/v1"),
                protocol: Some("anthropic"),
                credential: CredentialFields::Keyring,
                model: "m1",
            },
            &metadata,
        )
        .unwrap();
        assert!(written.contains("context_window = 128000"), "{written}");
        assert!(written.contains("max_output = 8192"), "{written}");
        assert!(written.contains("supports_images = true"), "{written}");

        let with_second = apply_model(&written, "custom-gw", "m2").unwrap();
        let switched = set_default_model(Some(&with_second), "m2").unwrap();
        assert!(switched.contains("default_model = \"m2\""), "{switched}");

        let removed_m2 = remove_model(&switched, "m2").unwrap();
        assert!(!removed_m2.contains("default_model"), "{removed_m2}");
        assert!(!removed_m2.contains("[models.\"m2\"]"), "{removed_m2}");
        assert!(removed_m2.contains("[models.\"m1\"]"), "{removed_m2}");

        let removed_provider = remove_provider(&removed_m2, "custom-gw").unwrap();
        assert!(
            !removed_provider.contains("[providers.custom-gw]"),
            "{removed_provider}"
        );
        assert!(
            !removed_provider.contains("[models.\"m1\"]"),
            "{removed_provider}"
        );
    }
}
