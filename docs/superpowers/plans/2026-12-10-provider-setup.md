# Setup Provider dengan Deteksi Model — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Pengguna cukup memasukkan endpoint dan API key; Nonius mendeteksi model yang tersedia, menyimpannya ke config, dan langsung bisa memakainya dari CLI maupun sesi TUI yang sedang berjalan.

**Architecture:** Tiga lapisan baru: `nonius-provider::discovery` (protokol daftar model + normalisasi URL), `nonius-config::update` (penulisan TOML yang mempertahankan format + preflight config gabungan), dan `nonius-core::provider_setup` (orkestrasi preset, ID provider, penyimpanan key, deteksi, tulis config). CLI dan TUI hanya menjadi UI; `Core` memuat ulang router setelah penyimpanan sehingga model baru langsung terdaftar.

**Tech Stack:** Rust 1.89, `reqwest` 0.13 (sudah ada), `toml_edit` 0.25 (baru), `url` 2 (sudah ada), `ratatui`/`crossterm` (TUI), `clap` (CLI).

**Spec:** `docs/superpowers/specs/2026-12-10-provider-setup-design.md`

## Global Constraints

- Rust 1.89, edition 2021, workspace lints: `clippy::all = warn`; verifikasi memakai `-D warnings`.
- Bahasa dokumentasi/komentar Indonesia; identifier kode Inggris.
- API key tidak pernah ditulis ke TOML, log, pesan error, atau ringkasan; hanya OS keyring atau nama variabel environment.
- Permintaan daftar model hanya dikirim ke endpoint yang dipilih pengguna, timeout total 20 detik.
- Endpoint Custom selalu kompatibel OpenAI; tidak ada field flavor baru di skema config.
- Penulisan config mempertahankan komentar/urutan (`toml_edit`) dan bersifat atomik (tulis file sementara lalu `rename`; di Windows fallback hapus-lalu-rename).
- Preflight memakai config gabungan efektif (global + proyek + `.env` + environment) sebelum key disimpan dan file disentuh.
- `NONIUS_PROVIDER`/profil yang memaku provider lain menggagalkan perintah; `NONIUS_MODEL`/`default_model` proyek yang menunjuk model lain yang terdaftar menghasilkan peringatan setelah preflight lolos.
- Tes dijalankan per crate (`cargo test -p ...`); jangan menjalankan `cargo test --workspace` di mesin ini (RAM 6,4 GB, linking tes penuh macet).
- Verifikasi akhir: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `just platforms`.

## Review Focus

- Endpoint yang menyembunyikan `/models` (proxy/router) tidak boleh membuat alur buntu: deteksi gagal/kosong membuka input model ID manual (Task 2, Task 5, Task 6).
- URL dengan trailing slash, `/v1`, `/v1/messages`, `/chat/completions`, atau port tidak boleh menghasilkan `//models` atau path ganda (Task 2).
- `NONIUS_PROVIDER` dan profil yang memaku provider lain harus menggagalkan perintah **sebelum** key disimpan dan file ditulis; `NONIUS_MODEL` yang menunjuk model lain hanya memberi peringatan bila provider-nya cocok (Task 1, Task 3).
- Keyring terkunci atau variabel environment tidak diset harus menghasilkan error jelas dan tidak menulis config (Task 3).
- Respons daftar model yang kosong, HTML, atau JSON rusak harus menjadi error yang bisa ditindaklanjuti, tanpa membocorkan key (Task 2, Task 6).
- Esc selama "Detecting models…" harus membatalkan dialog tanpa menunggu jaringan selesai; hasil deteksi yang datang terlambat diabaikan (Task 7).

## File Structure

- `crates/config/src/update.rs` — dokumen TOML: `apply_provider`, `apply_model`, `defines_provider`, `write_atomic`.
- `crates/config/src/lib.rs` — `pub mod update`; `ConfigLoader::load_with_overrides` dan refactor `load_with_env`.
- `crates/provider/src/discovery.rs` — `Flavor`, `default_chat_root`, `chat_root`, `models_url`, `auth_headers`, `parse_models`, `discover_models`.
- `crates/auth/src/api_keys.rs` — `resolve_with` (injectable loader) dan `resolve_keyring` sebagai pembungkus.
- `crates/core/src/provider_setup.rs` — `Preset`, `Credential`, `AddProviderRequest`, `AddProviderOutcome`, `KeySource`, `ProviderChoice`, `DiscoveryTarget`, `KeyStore`, `KeyringStore`, `chat_base`, `slug_for`, `prepare_provider`, `prepare_provider_here`, `load_config_here`, `local_environment`, `local_paths`, `discover_target`, `target_for_request`, `target_for_saved`, `flavor_for_provider`, `install_provider`, `install_provider_here`, `install_model`, `validate_model_id`.
- `crates/core/src/lib.rs` — field `config`/`config_paths`/`provider_override`/`environment`/`key_store`, `configured_providers`, `provider_discovery_target`, `add_provider`, `add_model_from_provider`, `reload_config`, builder setters, re-export tipe `provider_setup`.
- `frontends/cli/src/provider_cmd.rs` — subcommand `provider add`, alur interaktif, pemilihan model, ringkasan.
- `frontends/cli/src/setup_cmd.rs` — hanya `project_ollama` dan `write_env_example`.
- `frontends/cli/src/main.rs` — `Command::Provider`, setup interaktif async.
- `frontends/tui/src/provider_dialog.rs` — state machine dialog.
- `frontends/tui/src/dialogs.rs` — `render_prompt`, `render_list_with_error`.
- `frontends/tui/src/app.rs` — field dialog, `AppAction::Provider`/`AddModel`, sentinel "Add model…", render, hasil deteksi.
- `frontends/tui/src/lib.rs` — `&mut Core`, channel hasil deteksi, command `/provider`.
- `frontends/tui/src/model_picker.rs` — konstanta `ADD_MODEL_ENTRY`.

---

### Task 1: Penulisan config yang mempertahankan format + preflight

**Files:**
- Modify: `Cargo.toml` (tambahkan `toml_edit = "0.25"` di `[workspace.dependencies]`)
- Modify: `crates/config/Cargo.toml` (`toml_edit = { workspace = true }`)
- Create: `crates/config/src/update.rs`
- Modify: `crates/config/src/lib.rs` (`pub mod update;`, `ConfigLoader`)

**Interfaces:**
- Consumes: `Config`, `ConfigPaths`, `ConfigLoader`, `Environment`, `migrate::CURRENT_CONFIG_VERSION`.
- Produces:
  - `pub enum CredentialFields<'a> { None, Keyring, Environment(&'a str) }`
  - `pub struct ProviderUpdate<'a> { pub id: &'a str, pub base_url: Option<&'a str>, pub credential: CredentialFields<'a>, pub model: &'a str }`
  - `pub fn apply_provider(source: Option<&str>, update: &ProviderUpdate<'_>) -> nonius_protocol::Result<String>`
  - `pub fn apply_model(source: &str, provider: &str, model: &str) -> nonius_protocol::Result<String>`
  - `pub fn defines_provider(source: &str, provider_id: &str) -> bool`
  - `pub fn write_atomic(path: &std::path::Path, contents: &str) -> std::io::Result<()>`
  - `ConfigLoader::load_with_overrides(&self, global: Option<&str>, project: Option<&str>, environment: &Environment) -> nonius_protocol::Result<Config>`

- [ ] **Step 1: Tulis tes yang gagal untuk pembuatan dokumen dan komentar**

Tambahkan `mod tests` di `crates/config/src/update.rs` dengan tes:

```rust
#[test]
fn creates_a_minimal_document_for_a_new_file() {
    let output = apply_provider(None, &provider_update("custom-api-example-com", Some("https://api.example.com/v1"), "m")).unwrap();
    assert!(output.contains("version = 1"));
    assert!(output.contains("default_model = \"m\""));
    assert!(output.contains("[providers.custom-api-example-com]"));
    assert!(output.contains("api_key_keyring = true"));
    assert!(output.contains("[models.\"m\"]"));
    assert!(output.contains("provider = \"custom-api-example-com\""));
}

#[test]
fn preserves_comments_and_unrelated_tables() {
    let source = "# komentar pengguna\nversion = 1\ndefault_model = \"old\"\n\n[security]\naudit_log = false # tetap\n";
    let output = apply_provider(Some(source), &provider_update("openai", None, "new-model")).unwrap();
    assert!(output.contains("# komentar pengguna"));
    assert!(output.contains("audit_log = false # tetap"));
    assert!(output.contains("default_model = \"new-model\""));
}
```

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-config update::tests::creates_a_minimal_document_for_a_new_file`
Expected: FAIL — `update` module / `apply_provider` belum ada.

- [ ] **Step 3: Implementasikan `apply_provider`, `apply_model`, `defines_provider`, `write_atomic`**

Gunakan `toml_edit::DocumentMut`. Aturan yang harus dipenuhi:
- Dokumen baru: `version = crate::migrate::CURRENT_CONFIG_VERSION`, `default_model = "<model>"`, `[providers.<id>]`, `[models."<model>"]`.
- **Akses tabel memakai `Table::entry(id)`/`Table::entry(model)`, bukan indeks `doc["providers.<id>"]`.** `toml_edit` memperlakukan titik di indeks sebagai pemisah path; ID/model yang mengandung titik harus tetap satu kunci (model ditulis dengan tanda kutip).
- `base_url` hanya ditulis bila `Some`; bila entri provider sudah ada dengan `base_url` berbeda → `NoniusError::Config` dengan pesan yang menyebut ID dan menyarankan ID lain. Bila `None`, `base_url` lama tidak dihapus.
- `CredentialFields::Keyring`: set `api_key_keyring = true` dan hapus `api_key_env`; `Environment(var)`: set `api_key_env = var` dan hapus `api_key_keyring`; `None`: hapus kedua field (dipakai Ollama yang tidak memerlukan key).
- Bila `[models."<model>"]` sudah ada dengan provider berbeda → error konflik; bila provider sama → jangan sentuh tabel (metadata pengguna dipertahankan).
- `apply_model` tidak mengubah `default_model`; `apply_provider` selalu menulis `default_model = model`.
- `write_atomic`: buat parent, tulis `<file>.tmp-<pid>-<counter>`, `fs::rename`. Bila `rename` gagal di Windows karena target ada, `remove_file` lalu `rename` sekali; hapus file sementara bila tetap gagal.

- [ ] **Step 4: Tambahkan tes kredensial, konflik, idempotensi, dan atomik**

```rust
#[test]
fn keyring_credential_removes_api_key_env() { /* source dengan api_key_env, apply Keyring, assert !contains api_key_env */ }

#[test]
fn environment_credential_removes_keyring_flag() { /* assert api_key_env baru ada, api_key_keyring hilang */ }

#[test]
fn no_credential_removes_both_key_fields() {
    // source dengan api_key_env + api_key_keyring, apply CredentialFields::None,
    // assert kedua field hilang (Ollama tidak menulis kredensial)
}

#[test]
fn rejects_a_model_owned_by_another_provider_in_the_same_document() { /* source punya [models."m"] provider = "other" */ }

#[test]
fn apply_model_is_idempotent_and_preserves_metadata() { /* dua kali apply, context_window tetap, default_model tetap */ }

#[test]
fn handles_model_ids_and_provider_ids_with_dots() {
    let output = apply_provider(None, &provider_update("custom-api-example-com", None, "gpt-4.1")).unwrap();
    assert!(output.contains("[models.\"gpt-4.1\"]"));
}

#[test]
fn write_atomic_replaces_the_target_and_leaves_no_temp_file() { /* tulis, baca ulang, list dir hanya 1 file */ }
```

Run: `cargo test -p nonius-config update::tests`
Expected: PASS.

- [ ] **Step 5: Tulis tes preflight config gabungan**

Di `crates/config/src/lib.rs` tambahkan tes:

```rust
#[test]
fn load_with_overrides_merges_project_over_global() { /* global model a/provider a, project override model a/provider b → active provider b */ }

#[test]
fn load_with_overrides_rejects_an_active_provider_mismatch() {
    let loader = ConfigLoader::new(ConfigPaths::from_roots(None, Some(Path::new("project"))));
    let environment = Environment::from([("NONIUS_PROVIDER".into(), "other".into())]);
    let error = loader.load_with_overrides(Some(GLOBAL), None, &environment).unwrap_err();
    assert!(error.to_string().contains("does not match"));
}
```

`GLOBAL` berisi `version = 1`, `default_model = "m"`, `[providers.mine]`, `[models.m] provider = "mine"`.

- [ ] **Step 6: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-config load_with_overrides`
Expected: FAIL — method belum ada.

- [ ] **Step 7: Implementasikan `load_with_overrides`**

Refactor `load_with_env` menjadi:

```rust
pub fn load_with_env(&self, process_environment: &Environment) -> Result<Config> {
    let global = read_optional_file(self.paths.global_config.as_deref())?;
    let project = read_optional_file(self.paths.project_config.as_deref())?;
    self.load_with_overrides(global.as_deref(), project.as_deref(), process_environment)
}

pub fn load_with_overrides(
    &self,
    global_source: Option<&str>,
    project_source: Option<&str>,
    process_environment: &Environment,
) -> Result<Config> {
    let dotenv_source = read_optional_file(self.paths.dotenv.as_deref())?;
    let mut merged = toml::Value::Table(toml::Table::new());
    if let Some(source) = global_source {
        merge_values(&mut merged, parse_config(source, "global configuration")?);
    }
    if let Some(source) = project_source {
        merge_values(&mut merged, parse_config(source, "project configuration")?);
    }
    let dotenv_environment = dotenv_source
        .as_deref()
        .map(parse_dotenv)
        .transpose()?
        .unwrap_or_default();
    let environment = env::merge(dotenv_environment, process_environment);
    let raw: RawConfig = merged.try_into().map_err(|error| {
        NoniusError::Config(format!("invalid configuration structure: {error}"))
    })?;
    Config::from_raw(raw, &environment)
}
```

`None` berarti file tidak ada; pemanggil yang menimpa file mengirim `Some(source)`.

- [ ] **Step 8: Jalankan tes config dan commit**

Run: `cargo test -p nonius-config`
Expected: PASS.

```bash
git add Cargo.toml Cargo.lock crates/config/Cargo.toml crates/config/src/lib.rs crates/config/src/update.rs
git commit -m "feat(config): add format-preserving provider config updates"
```

---

### Task 2: Discovery daftar model per protokol

**Files:**
- Create: `crates/provider/src/discovery.rs`
- Modify: `crates/provider/src/lib.rs` (`pub mod discovery;`)
- Modify: `crates/provider/Cargo.toml` (tidak perlu dependensi baru; `reqwest`, `tokio`, `serde_json`, `url` sudah ada)

**Interfaces:**
- Consumes: `crate::http::require_success`, `crate::map_reqwest_error`, `NoniusError`.
- Produces:
  - `pub enum Flavor { OpenAi, Anthropic, Gemini, Ollama }` (`Clone, Copy, Debug, PartialEq, Eq`)
  - `Flavor::as_str(self) -> &'static str`
  - `pub fn default_chat_root(flavor: Flavor) -> &'static str`
  - `pub fn chat_root(flavor: Flavor, endpoint: Option<&str>) -> nonius_protocol::Result<Option<String>>`
  - `pub fn models_url(flavor: Flavor, chat_root: Option<&str>) -> nonius_protocol::Result<String>`
  - `pub fn auth_headers(flavor: Flavor, chat_root: Option<&str>, key: Option<&str>) -> Vec<(&'static str, String)>`
  - `pub fn parse_models(flavor: Flavor, body: &str) -> nonius_protocol::Result<Vec<String>>`
  - `pub async fn discover_models(flavor: Flavor, endpoint: Option<&str>, key: Option<&str>) -> nonius_protocol::Result<Vec<String>>`

- [ ] **Step 1: Tulis tes normalisasi URL yang gagal**

```rust
#[test]
fn chat_root_normalizes_openai_and_anthropic_roots() {
    assert_eq!(chat_root(Flavor::OpenAi, Some("https://api.openai.com/")).unwrap(), Some("https://api.openai.com/v1".into()));
    assert_eq!(chat_root(Flavor::OpenAi, Some("https://openrouter.ai/api/v1/chat/completions")).unwrap(), Some("https://openrouter.ai/api/v1".into()));
    assert_eq!(chat_root(Flavor::Anthropic, Some("https://proxy.example/v1/messages/")).unwrap(), Some("https://proxy.example".into()));
    assert_eq!(chat_root(Flavor::Anthropic, None).unwrap(), None);
}

#[test]
fn chat_root_adds_v1_for_ollama_and_gemini_custom_endpoints() {
    assert_eq!(chat_root(Flavor::Ollama, Some("http://192.168.1.5:11434")).unwrap(), Some("http://192.168.1.5:11434/v1".into()));
    assert_eq!(chat_root(Flavor::Ollama, None).unwrap(), None);
    assert_eq!(chat_root(Flavor::Gemini, Some("https://gateway.example/v1")).unwrap(), Some("https://gateway.example/v1".into()));
    assert_eq!(chat_root(Flavor::Gemini, None).unwrap(), None);
}

#[test]
fn models_url_uses_each_protocol_without_double_slashes() {
    assert_eq!(models_url(Flavor::OpenAi, None).unwrap(), "https://api.openai.com/v1/models");
    assert_eq!(models_url(Flavor::Anthropic, Some("https://api.anthropic.com/")).unwrap(), "https://api.anthropic.com/v1/models?limit=1000");
    assert_eq!(models_url(Flavor::Gemini, None).unwrap(), "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000");
    assert_eq!(models_url(Flavor::Ollama, Some("http://localhost:11434/v1")).unwrap(), "http://localhost:11434/api/tags");
    assert_eq!(models_url(Flavor::Ollama, None).unwrap(), "http://localhost:11434/api/tags");
}

#[test]
fn rejects_endpoints_without_http_scheme_or_host() {
    assert!(chat_root(Flavor::OpenAi, Some("api.example.com/v1")).is_err());
    assert!(chat_root(Flavor::OpenAi, Some("ftp://example.com")).is_err());
    assert!(chat_root(Flavor::OpenAi, Some("https:///v1")).is_err());
}

#[test]
fn auth_headers_follow_each_protocol() {
    // OpenAI/Ollama-kompatibel: Authorization Bearer
    // Anthropic: x-api-key + anthropic-version
    // Gemini native (root None): x-goog-api-key; Gemini dengan root: Authorization Bearer
}
```

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-provider discovery::tests::models_url_uses_each_protocol_without_double_slashes`
Expected: FAIL — modul belum ada.

- [ ] **Step 3: Implementasikan normalisasi dan URL builder**

Aturan persis (spesifikasi §Normalisasi base URL):
- Validasi dengan `url::Url::parse`: skema `http`/`https`, host ada, tanpa query/fragment. Error `NoniusError::Config` bila tidak valid.
- OpenAi/Custom: trim `/`; buang akhiran `/chat/completions`; bila host persis `api.openai.com` dan path kosong → tambah `/v1`; selain itu path dipertahankan.
- Anthropic: trim `/`; buang `/v1/messages` lalu `/v1`, hasil tanpa `/v1`.
- Gemini: `None` → `None`; `Some` → aturan OpenAi (adapter Gemini memperlakukan `base_url` sebagai endpoint kompatibel OpenAI).
- Ollama: trim `/`; buang `/chat/completions`; bila belum berakhiran `/v1` → tambah `/v1`.
- `default_chat_root`: OpenAi `https://api.openai.com/v1`, Anthropic `https://api.anthropic.com`, Gemini `https://generativelanguage.googleapis.com/v1beta/openai`, Ollama `http://localhost:11434/v1`.

`models_url`:
- OpenAi: `{root}/models`, root default `https://api.openai.com/v1`.
- Anthropic: `{root}/v1/models?limit=1000`, root default `https://api.anthropic.com`.
- Gemini: root `None` → `https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000`; root `Some` → `{root}/models`.
- Ollama: buang akhiran `/v1` dari root (default `http://localhost:11434`) lalu `/api/tags`.

Satu halaman dengan `limit`/`pageSize` 1000 cukup untuk katalog saat ini; paginasi tidak diikuti (catat di komentar modul).

Header (hanya bila key tersedia): OpenAi/Ollama `Authorization: Bearer <key>`; Anthropic `x-api-key: <key>` + `anthropic-version: 2023-06-01`; Gemini native (root `None`) `x-goog-api-key: <key>`; Gemini dengan root `Some` memakai `Authorization: Bearer`.

- [ ] **Step 4: Tulis tes parser yang gagal**

Gunakan fixture inline:

```rust
#[test]
fn parse_openai_filters_non_chat_models() {
    let body = r#"{"data":[{"id":"gpt-4o"},{"id":"text-embedding-3-small"},{"id":"whisper-1"},{"id":"dall-e-3"},{"id":"gpt-4o-mini"}]}"#;
    assert_eq!(parse_models(Flavor::OpenAi, body).unwrap(), ["gpt-4o", "gpt-4o-mini"]);
}

#[test]
fn parse_anthropic_reads_data_ids() { /* {"data":[{"id":"claude-sonnet-4-5"}]} */ }

#[test]
fn parse_gemini_keeps_generate_content_and_strips_prefix() {
    let body = r#"{"models":[{"name":"models/gemini-2.5-pro","supportedGenerationMethods":["generateContent"]},{"name":"models/text-embedding-004","supportedGenerationMethods":["embedContent"]}]}"#;
    assert_eq!(parse_models(Flavor::Gemini, body).unwrap(), ["gemini-2.5-pro"]);
}

#[test]
fn parse_ollama_reads_model_names() { /* {"models":[{"name":"llama3.2:latest"}]} */ }

#[test]
fn rejects_malformed_json() {
    assert!(parse_models(Flavor::OpenAi, "<html>blocked</html>").is_err());
}
```

Filter non-chat OpenAI (case-insensitive substring pada id): `embedding`, `tts`, `whisper`, `transcribe`, `dall-e`, `moderation`, `image`, `audio`, `realtime`. Dedupe tanpa mengubah urutan API. Gemini hanya `generateContent`.

- [ ] **Step 5: Implementasikan `parse_models` dan `discover_models`**

`discover_models`:
1. `chat_root` → `models_url` → header dari `auth_headers`.
2. `reqwest::Client::builder().timeout(Duration::from_secs(20))`.
3. Kirim GET, `require_success(response, &CancellationToken::new())`, baca body teks, `parse_models`.
4. Error transport memakai `map_reqwest_error`; body error HTTP tidak boleh menyertakan header/key.

- [ ] **Step 6: Tambahkan tes HTTP lokal**

`#[tokio::test]` dengan `std::net::TcpListener` di `127.0.0.1:0` pada thread terpisah:
- Server membaca request sampai `\r\n\r\n`, mengirim `HTTP/1.1 200 OK` + JSON satu model.
- Tes memanggil `discover_models(Flavor::OpenAi, Some(&format!("http://127.0.0.1:{port}/v1")), Some("test-key"))`.
- Assert hasil `["tiny-model"]`, request line berisi `GET /v1/models HTTP/1.1`, dan header `authorization: Bearer test-key`.

Run: `cargo test -p nonius-provider discovery::tests`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/provider/src/lib.rs crates/provider/src/discovery.rs
git commit -m "feat(provider): discover models from provider endpoints"
```

---

### Task 3: Orkestrasi setup provider di `nonius-core`

**Files:**
- Create: `crates/core/src/provider_setup.rs`
- Modify: `crates/core/src/lib.rs` (`pub mod provider_setup;` + re-export)
- Modify: `crates/core/Cargo.toml` (`url = { workspace = true }`; tanpa dev-dependency baru)
- Modify: `crates/auth/src/api_keys.rs` (ekspos `resolve_with` dan jadikan `resolve_keyring` pembungkus)

**Interfaces:**
- Consumes: `nonius_provider::discovery::{Flavor, chat_root, default_chat_root, discover_models}`, `nonius_config::{Config, ConfigLoader, paths::ConfigPaths, env::{Environment, merge, parse_dotenv}}`, `nonius_auth::keyring`.
- Produces (modul `pub mod provider_setup` di `nonius_core`):
  - `pub enum Preset { OpenAi, Anthropic, Gemini, Ollama, Custom }` (`Clone, Copy, Debug, PartialEq, Eq`) dengan `parse`, `fixed_id(self) -> Option<&'static str>`, `flavor(self) -> Flavor`, `label(self) -> &'static str`, `env_var(self) -> Option<&'static str>` (`OPENAI_API_KEY`/`ANTHROPIC_API_KEY`/`GEMINI_API_KEY`; `None` untuk Ollama/Custom)
  - `pub const PRESETS: [Preset; 5]`
  - `pub enum Credential { Key(String), Env(String), Existing }` (`Clone, Debug, PartialEq, Eq`)
  - `pub struct AddProviderRequest { pub preset: Preset, pub endpoint: Option<String>, pub id: Option<String>, pub credential: Credential }` (`Clone, Debug, PartialEq, Eq`)
  - `pub enum KeySource { Keyring, Environment(String), None }` (`Clone, Debug, PartialEq, Eq`)
  - `pub struct AddProviderOutcome { pub provider_id: String, pub base_url: Option<String>, pub model: String, pub key_source: KeySource, pub warnings: Vec<String> }`
  - `pub struct ProviderChoice { pub id: String, pub base_url: Option<String> }` (`Clone, Debug, PartialEq, Eq`)
  - `pub struct DiscoveryTarget { pub flavor: Flavor, pub endpoint: Option<String>, pub key: Option<String> }` (`Clone, Debug`)
  - `pub trait KeyStore: Send + Sync { fn store(&self, provider_id: &str, key: &str) -> nonius_protocol::Result<()>; fn load(&self, provider_id: &str) -> nonius_protocol::Result<Option<String>>; }`
  - `pub struct KeyringStore;` yang mengimplementasikan `KeyStore` lewat `nonius_auth::keyring::{store, load}`
  - `pub struct PreparedProvider { pub id: String, pub base_url: Option<String> }`
  - `pub fn chat_base(preset: Preset, endpoint: Option<&str>) -> nonius_protocol::Result<Option<String>>`
  - `pub fn slug_for(endpoint: &str) -> nonius_protocol::Result<String>`
  - `pub fn prepare_provider(config: &Config, request: &AddProviderRequest) -> nonius_protocol::Result<PreparedProvider>`
  - `pub fn local_environment() -> nonius_protocol::Result<Environment>`
  - `pub fn local_paths() -> nonius_protocol::Result<nonius_config::paths::ConfigPaths>`
  - `pub fn load_config_here() -> nonius_protocol::Result<Config>`
  - `pub fn prepare_provider_here(request: &AddProviderRequest) -> nonius_protocol::Result<PreparedProvider>`
  - `pub async fn discover_target(target: DiscoveryTarget) -> nonius_protocol::Result<Vec<String>>`
  - `pub fn target_for_request(request: &AddProviderRequest, key: Option<String>) -> DiscoveryTarget`
  - `pub fn target_for_saved(config: &Config, provider_id: &str) -> nonius_protocol::Result<DiscoveryTarget>`
  - `pub fn install_provider(paths: &ConfigPaths, environment: &Environment, request: &AddProviderRequest, model: &str, key_store: &dyn KeyStore) -> nonius_protocol::Result<AddProviderOutcome>`
  - `pub fn install_provider_here(request: &AddProviderRequest, model: &str, key_store: &dyn KeyStore) -> nonius_protocol::Result<AddProviderOutcome>`
  - `pub fn install_model(paths: &ConfigPaths, environment: &Environment, provider_id: &str, model: &str) -> nonius_protocol::Result<()>`
  - `pub fn flavor_for_provider(provider_id: &str) -> Flavor`
  - `pub fn validate_model_id(model: &str) -> nonius_protocol::Result<()>`
- `Credential` dipetakan ke `update::CredentialFields`: `Key` → `Keyring`; `Env(var)` → `Environment(var)`; `Existing` → `Keyring` untuk flavor non-Ollama dan `None` untuk Ollama (Ollama tidak memakai key). `KeyringStore::store` memanggil `nonius_auth::keyring::store(id, key.to_owned(), None)` (`keyring::store` menerima `String`), `KeyringStore::load` memakai `nonius_auth::keyring::load`, dan error store dibungkus pesan yang menyebut `api_key_env` (mis. "the credential store is unavailable; unlock it or set `api_key_env`").

- [ ] **Step 1: Tulis tes preset, slug, dan ID provider yang gagal**

```rust
#[test]
fn presets_map_to_provider_ids_and_flavors() {
    assert_eq!(Preset::OpenAi.fixed_id(), Some("openai"));
    assert_eq!(Preset::Custom.fixed_id(), None);
    assert_eq!(Preset::Custom.flavor(), Flavor::OpenAi);
    assert!(Preset::parse("nope").is_err());
}

#[test]
fn slug_uses_host_and_port() {
    assert_eq!(slug_for("https://api.example.com/v1").unwrap(), "custom-api-example-com");
    assert_eq!(slug_for("http://192.168.1.5:11434").unwrap(), "custom-192-168-1-5-11434");
}

#[test]
fn reuses_an_existing_provider_with_the_same_endpoint() {
    // config punya provider "custom-api-example-com" base_url https://api.example.com/v1
    // request Custom endpoint sama, id None → PreparedProvider.id = "custom-api-example-com"
}

#[test]
fn rejects_a_different_endpoint_on_the_same_provider_id() {
    // provider bernama sama, base_url berbeda → error yang menyarankan --id
}

#[test]
fn honors_an_explicit_custom_id_and_rejects_invalid_ids() {
    // id "team-gateway" diterima untuk endpoint baru; id "bad/id" dan id dengan titik ditolak
}

#[test]
fn explicit_custom_id_reuses_the_same_endpoint_and_rejects_a_different_one() {
    // provider "team-gateway" base_url https://api.example.com/v1
    // request Custom id "team-gateway" endpoint sama → Ok dengan base_url lama
    // request Custom id "team-gateway" endpoint https://other.example/v1 → Err menyarankan id lain
}

#[test]
fn treats_the_default_endpoint_as_no_base_url() {
    // OpenAI endpoint https://api.openai.com/v1 → base_url None
    // Ollama endpoint http://localhost:11434/v1 → base_url None
}
```

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-core provider_setup::tests::slug_uses_host_and_port`
Expected: FAIL — modul belum ada.

- [ ] **Step 3: Implementasikan preset, normalisasi, dan resolusi ID**

- `chat_base(preset, endpoint)` memanggil `discovery::chat_root(preset.flavor(), endpoint)`; untuk `Custom` endpoint wajib (`NoniusError::Config` bila kosong). Bila hasil sama dengan `default_chat_root(flavor)` untuk preset bawaan, normalisasi ke `None`.
- `prepare_provider`:
  1. `root = chat_base(...)`.
  2. Preset bawaan → id tetap; bila config punya id itu dengan `base_url` berbeda (bandingkan `Option<String>` setelah normalisasi default dan trim `/`) → error. Bila sama, `base_url` = nilai lama; bila tidak ada, `base_url` = `root`.
  3. Custom + `id` eksplisit → validasi `[A-Za-z0-9_-]+`; bila config punya id itu dengan root berbeda → error; bila sama → pakai `base_url` lama; bila belum ada → pakai id itu + `root`.
  4. Custom tanpa id → cari provider di config dengan root sama (root provider = `base_url` atau `default_chat_root(flavor_for_provider(id))`, dibandingkan setelah trim `/`) → pakai ulang id + `base_url` lama; jika tidak ada, `slug_for(endpoint)`; bila slug dipakai root berbeda → error menyarankan `--id`.
- `flavor_for_provider("anthropic"|"gemini"|"ollama")` → flavor masing-masing; lainnya `OpenAi`.
- `validate_model_id`: tolak kosong/whitespace; hanya izinkan ASCII alfanumerik dan `. - _ : /` (sama dengan validasi `valid_model` lama) agar ID aman ditulis ke TOML dan dipakai di CLI/TUI.
- `target_for_saved`: provider harus ada; `key = config.providers[id].api_key().map(str::to_owned)`; bila `key` None dan flavor bukan Ollama → `NoniusError::Config("No API key available for provider '<id>'; run `nonius auth store <id>` or set api_key_env")`.

- [ ] **Step 4: Tulis tes instalasi yang gagal**

```rust
#[test]
fn writes_the_key_before_writing_config() { /* MemoryKeyStore mencatat urutan; assert store dipanggil dan config memuat provider */ }

#[test]
fn does_not_store_the_key_when_preflight_fails() {
    // environment NONIUS_PROVIDER = "other" → install_provider Err, store kosong, file tidak ada
}

#[test]
fn key_store_failure_mentions_api_key_env_and_leaves_the_config_untouched() { /* KeyStore Err → pesan menyebut api_key_env */ }

#[test]
fn rejects_a_missing_env_key_before_writing() { /* Credential::Env("MISSING") untuk OpenAI → Err, tidak ada tulis */ }

#[test]
fn rejects_a_missing_existing_key_before_writing() { /* Credential::Existing, KeyStore::load None → Err */ }

#[test]
fn rejects_a_model_registered_to_another_provider() { /* merged models punya "m" provider "other" → Err, tidak ada tulis */ }

#[test]
fn warns_when_project_or_environment_overrides_the_default_model() {
    // env NONIUS_MODEL = "other" dengan model "other" terdaftar → outcome.warnings tidak kosong
}

#[test]
fn accepts_a_config_without_a_default_model() { /* global tanpa default_model → sukses, default_model ditulis */ }
```

- [ ] **Step 5: Implementasikan `install_provider`**

Urutan wajib:
1. Baca source global (`fs::read_to_string`; `NotFound` → `None`) dan proyek.
2. `ConfigLoader::new(paths.clone()).load_with_overrides(global, project, environment)` → config efektif.
3. `prepare_provider`.
4. `validate_model_id(model)`; konflik model: `config.models.get(model)` ada dengan provider berbeda → error.
5. `update::apply_provider(global, &ProviderUpdate { ... })` → `proposed` (hanya di memori).
6. `loader.load_with_overrides(Some(&proposed), project, environment)` → `validated`; error apa pun menggagalkan sebelum key disimpan.
7. Preflight kredensial memakai `validated`/`key_store`, **sebelum** menyimpan dan menulis:
   - `Credential::Key(key)`: tolak key kosong/whitespace.
   - `Credential::Env(var)`: untuk flavor bukan Ollama, `validated.providers[id].api_key()` harus `Some`; bila tidak, error yang menyebut `var`.
   - `Credential::Existing`: untuk flavor bukan Ollama, `key_store.load(id)?` harus `Some`.
8. Bila `Credential::Key(key)` → `key_store.store(id, key)`.
9. `update::write_atomic(global_path, &proposed)`; error bila `paths.global_config` None.
10. Warning bila `validated.active_model != Some(model)`.
11. Kembalikan `AddProviderOutcome` (`key_source`: `Keyring`/`Environment(var)`/`None` untuk Ollama tanpa key).

- [ ] **Step 6: Tulis tes dan implementasi `install_model`**

```rust
#[test]
fn install_model_uses_the_layer_that_defines_the_provider() {
    // provider hanya di project → models masuk project, global tidak berubah
    // provider di global → models masuk global
}

#[test]
fn install_model_rejects_a_cross_provider_model() { /* model "m" milik provider lain → Err */ }

#[test]
fn install_model_keeps_default_model_unchanged() { /* default_model tetap model lama */ }
```

Aturan: pilih file target berdasarkan `update::defines_provider` (global dulu, lalu proyek); bila tidak ada di keduanya → error. Cek konflik model pada config efektif **sebelum** apply (provider berbeda → error; provider sama → sukses tanpa menulis). Setelah `apply_model`, validasi memakai `load_with_overrides` dengan source target yang diganti, lalu tulis atomik.

- [ ] **Step 7: Implementasikan helper lingkungan dan deteksi**

- `local_environment`: baca `local_paths()?.dotenv` bila ada, `parse_dotenv`, lalu `merge(dotenv, &std::env::vars().collect())`.
- `local_paths`: `ConfigPaths::discover(&std::env::vars().collect(), None)`.
- `load_config_here`: `ConfigLoader::new(local_paths()?).load_with_env(&std::env::vars().collect())`.
- `prepare_provider_here`: `prepare_provider(&load_config_here()?, request)`.
- `target_for_request`: flavor dari preset, endpoint dari request, key dari argumen.
- `discover_target`: `discovery::discover_models(target.flavor, target.endpoint.as_deref(), target.key.as_deref())`.
- `install_provider_here`: `install_provider(&local_paths()?, &local_environment()?, request, model, key_store)`.

- [ ] **Step 8: Jalankan tes core dan commit**

Run: `cargo test -p nonius-core provider_setup`
Expected: PASS.

```bash
git add crates/auth/src/api_keys.rs crates/core/Cargo.toml crates/core/src/lib.rs crates/core/src/provider_setup.rs
git commit -m "feat(core): orchestrate provider setup and model discovery"
```

---

### Task 4: Integrasi `Core` dan muat ulang router

**Files:**
- Modify: `crates/core/src/lib.rs`
- Test: `crates/core/src/lib.rs` (`mod tests`)

**Interfaces:**
- Consumes: `provider_setup::{AddProviderRequest, AddProviderOutcome, DiscoveryTarget, KeyStore, KeyringStore, install_provider, install_model, target_for_saved}`.
- Produces (di `Core`):
  - `pub fn configured_providers(&self) -> Vec<ProviderChoice>`
  - `pub fn provider_discovery_target(&self, provider_id: &str) -> Result<DiscoveryTarget>`
  - `pub fn add_provider(&mut self, request: &AddProviderRequest, model: &str) -> Result<AddProviderOutcome>`
  - `pub fn add_model_from_provider(&mut self, provider_id: &str, model: &str) -> Result<()>`
  - `fn reload_config(&mut self) -> Result<()>`
  - `CoreBuilder::with_config_paths(mut self, paths: ConfigPaths) -> Self`
  - `CoreBuilder::with_environment(mut self, environment: Environment) -> Self`
  - `CoreBuilder::with_key_store(mut self, store: Arc<dyn KeyStore>) -> Self`
- Re-export di root `nonius_core`: `AddProviderOutcome`, `AddProviderRequest`, `Credential`, `Preset`, `PRESETS`, `ProviderChoice`, `KeySource`, `DiscoveryTarget`; `pub mod provider_setup` tetap publik untuk CLI.

- [ ] **Step 1: Tulis tes `configured_providers` dan reload yang gagal**

```rust
#[test]
fn configured_providers_lists_ids_and_endpoints() { /* config dua provider → urut id, base_url ikut */ }

#[test]
fn reload_config_adds_new_models_to_the_router() {
    // temp home config.toml: model "one" provider "mock"
    // CoreBuilder::from_config(config, workspace)
    //     .with_provider(mock)
    //     .with_config_paths(paths)
    //     .with_session_store(SessionStore::in_memory().unwrap())
    //     .build()
    // tambahkan [models."two"] provider "mock" ke config.toml, panggil reload_config (lewat helper test),
    // assert available_models berisi "one" dan "two"
}
```

Gunakan helper `TestDir` yang sudah ada di `mod tests`; jangan menambah dependency `tempfile`.

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-core configured_providers_lists_ids_and_endpoints`
Expected: FAIL — method belum ada.

- [ ] **Step 3: Tambahkan field dan builder**

- `Core { config: Config, config_paths: ConfigPaths, provider_override: Option<Arc<dyn LlmProvider>>, environment: Environment, key_store: Arc<dyn KeyStore>, ... }`.
- `CoreBuilder::discover` menyimpan environment proses dan `Arc::new(KeyringStore)`; `from_config` memakai `std::env::vars().collect()` dan `KeyringStore`.
- `with_config_paths`/`with_environment`/`with_key_store` untuk tes.
- `CoreBuilder::build` menyimpan kelima field dan memakai `resolve_with` dengan `self.key_store` (bukan keyring global langsung) saat `provider_override` None; `provider_override` tetap dipakai `ModelRouter::from_config`.

- [ ] **Step 4: Implementasikan method**

```rust
pub fn configured_providers(&self) -> Vec<ProviderChoice> {
    self.config.providers.iter()
        .map(|(id, provider)| ProviderChoice { id: id.clone(), base_url: provider.base_url.clone() })
        .collect()
}

fn reload_config(&mut self) -> Result<()> {
    let mut config = ConfigLoader::new(self.config_paths.clone())
        .load_with_env(&self.environment)?;
    if self.provider_override.is_none() {
        nonius_auth::api_keys::resolve_with(&mut config, |id| self.key_store.load(id))?;
    }
    self.router = ModelRouter::from_config(&config, self.provider_override.clone())?;
    self.config = config;
    Ok(())
}
```

- `add_provider`: `provider_setup::install_provider(&self.config_paths, &self.environment, request, model, self.key_store.as_ref())?` lalu `reload_config()`; kembalikan outcome.
- `add_model_from_provider`: bila `provider_override.is_none()`, `flavor_for_provider(id) != Flavor::Ollama`, dan `self.config.providers.get(id)` ada, pastikan key tersedia — pakai `api_key()`, atau `self.key_store.load(id)` bila provider memakai `api_key_keyring` — sebelum menulis; lalu `provider_setup::install_model(...)?` dan `reload_config()`. Provider yang tidak ada diserahkan ke `install_model` untuk error yang jelas.
- `provider_discovery_target`: clone `self.config`, isi key keyring yang belum ter-resolve lewat `self.key_store.load(id)` (hanya bila `api_key_keyring`), lalu `provider_setup::target_for_saved(&config, provider_id)`.

- [ ] **Step 5: Tulis dan jalankan tes `add_model_from_provider`**

```rust
#[test]
fn add_model_from_provider_writes_the_project_layer_and_reloads() {
    // workspace/nonius.toml berisi provider "mock" + model "one"
    // Core dari from_config(config, workspace) + provider override mock + SessionStore::in_memory
    // add_model_from_provider("mock", "two") → nonius.toml memuat model two, available_models berisi two
    // default_model tetap "one"
}
```

Run: `cargo test -p nonius-core configured_providers reload_config add_model_from_provider`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/core/src/lib.rs
git commit -m "feat(core): install providers and reload the model router"
```

---

### Task 5: CLI `nonius provider add` dan setup berbasis deteksi

**Files:**
- Create: `frontends/cli/src/provider_cmd.rs`
- Modify: `frontends/cli/src/main.rs` (`mod provider_cmd;`, `Command::Provider`, arm setup)
- Modify: `frontends/cli/src/setup_cmd.rs` (hapus alur interaktif lama; sisakan `project_ollama`, `write_env_example`)

**Interfaces:**
- Consumes: `nonius_core::{Preset, PRESETS, AddProviderRequest, Credential, ProviderChoice, credentials}` dan `nonius_core::provider_setup::{discover_target, install_provider_here, local_environment, prepare_provider_here, target_for_request, validate_model_id, KeyringStore}`.
- Produces:
  - `#[derive(clap::Subcommand)] pub enum ProviderCommand { Add(AddProviderArgs) }`
  - `#[derive(clap::Args)] pub struct AddProviderArgs { provider: Option<String>, endpoint: Option<String>, id: Option<String>, model: Option<String>, key_stdin: bool, key_env: Option<String> }`
  - `pub async fn run(command: ProviderCommand) -> Result<()>`
  - `pub async fn interactive_setup(project_root: &Path) -> Result<()>`
  - `setup_cmd::project_ollama(root: &Path, model: &str) -> Result<()>` (tetap)

- [ ] **Step 1: Tulis tes parsing flag yang gagal**

Di `frontends/cli/src/main.rs` `mod tests`:

```rust
#[test]
fn parses_provider_add_flags() {
    let cli = Cli::try_parse_from(["nonius", "provider", "add", "--provider", "custom", "--endpoint", "https://api.example.com/v1", "--key-stdin", "--model", "m"]).unwrap();
    // assert varian Provider::Add dengan field sesuai
}
```

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-cli parses_provider_add_flags`
Expected: FAIL — subcommand belum ada.

- [ ] **Step 3: Tambahkan subcommand dan argumen**

Di `Command`:

```rust
/// Add a provider endpoint, detect its models, and save the choice.
Provider {
    #[command(subcommand)]
    command: provider_cmd::ProviderCommand,
},
```

Arm `run`: `Some(Command::Provider { command }) => { provider_cmd::run(command).await?; Ok(ExitCode::SUCCESS) }`.

`Command::Setup` interaktif menjadi `provider_cmd::interactive_setup(&project_root).await?`; `--model` tetap `spawn_blocking(project_ollama)`.

- [ ] **Step 4: Tulis tes validasi mode non-interaktif yang gagal**

Di `provider_cmd.rs`:

```rust
#[test]
fn rejects_unknown_presets() { assert!(parse_preset("nope").is_err()); }

#[test]
fn requires_endpoint_for_custom_preset() { /* validate_unattended(Custom, None, Key, Some("m")) → Err berisi endpoint */ }

#[test]
fn requires_a_credential_source_without_a_terminal() { /* preset OpenAI, credential None → Err berisi --key-stdin/--key-env */ }

#[test]
fn allows_ollama_without_a_credential() { /* preset Ollama, credential None, model Some → Ok */ }

#[test]
fn requires_a_model_without_a_terminal() { /* model None → Err berisi --model */ }

#[test]
fn skips_discovery_when_a_model_flag_is_present() { /* needs_discovery(args.model=Some) == false */ }

#[test]
fn summary_names_provider_model_endpoint_and_key_source() { /* render_summary memuat id, model, endpoint, "keyring" */ }
```

Fungsi bantu yang diuji: `parse_preset(&str) -> Result<Preset>`, `validate_unattended(preset, endpoint, credential, model) -> Result<()>`, `needs_discovery(&AddProviderArgs) -> bool`, `render_summary(&AddProviderOutcome) -> String`.

- [ ] **Step 5: Implementasikan alur `add`**

1. `let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();`
2. Preset: dari `--provider`; jika tidak ada dan interaktif → menu `PRESETS`; jika tidak → error.
3. Endpoint: Custom wajib dari `--endpoint` atau prompt; preset lain menampilkan prompt opsional `Endpoint [default]:` (Enter = default). Panggil `prepare_provider_here` untuk memvalidasi endpoint/konflik dan mendapatkan `prepared.id` sebelum meminta key.
4. Kredensial:
   - `--key-env VAR` → `Credential::Env(VAR)`.
   - `--key-stdin` → baca stdin sampai EOF, trim; kosong → error. `--key-stdin` dan `--key-env` bersamaan → error.
   - Interaktif, Ollama → `Credential::Existing` tanpa prompt.
   - Interaktif lainnya: bila `credentials::load(prepared.id)` sukses dan `Some` → `Credential::Existing`; bila env standar preset terisi → `Credential::Env`; selain itu `rpassword::prompt_password` → `Credential::Key`.
   - Non-interaktif tanpa flag (bukan Ollama) → error yang menyebut `--key-stdin`/`--key-env`.
5. Deteksi bila `needs_discovery` (tidak ada `--model`) dan kredensial tersedia:
   - Key → pakai key; Env → `local_environment()?.get(var).cloned()` (bila tidak ada, error yang menyebut `var`); Existing → `credentials::load(prepared.id)?`.
   - Cetak `Detecting models…` sebelum menunggu.
   - Kegagalan: interaktif → tampilkan error, minta model ID manual (Enter = model bawaan preset bila ada); non-interaktif → error.
6. Pilih model: tampilkan maksimal 20 model bernomor; Enter = pertama; `m` = ketik ID manual. Validasi dengan `validate_model_id`.
7. `install_provider_here(&request, &model, &KeyringStore)`; error keyring/konflik tampil apa adanya.
8. Cetak `render_summary` (provider, endpoint, model, sumber key, path config global) dan setiap warning.

- [ ] **Step 6: Implementasikan `interactive_setup`**

- Cek `CoreBuilder::global_config_path()`; bila ada → pesan "already exists; use `nonius provider add`", tulis `.env.example`, selesai.
- Wajib TTY; jalankan alur `add` interaktif (file global dijamin belum ada karena pemeriksaan di atas).
- Setelah config ditulis, buka file hasil dengan `OpenOptions::append` (awali dengan newline bila perlu) dan tulis isi `frontends/cli/templates/setup-options.toml` (hanya komentar TOML). Kegagalan append dilaporkan sebagai warning, bukan error.
- Tulis `.env.example` lewat `setup_cmd::write_env_example` (jadikan `pub(crate)`).

- [ ] **Step 7: Pangkas `setup_cmd.rs`**

Hapus `Provider`, `PROVIDERS`, `interactive`, `configure_key`, `prompt`, dan `valid_model`; pertahankan `OPTIONS_TEMPLATE`, `write_config`/`write_new_file`, dan renderer khusus `project_ollama` (ganti nama `render_config` → `render_ollama_config(model: &str) -> String`, tanpa field kredensial). Validasi model ID memakai `provider_setup::validate_model_id` (dipakai `project_ollama` juga).
- Tes `cloud_setup_records_only_credential_sources`/`ollama_setup_accepts_tags...` diganti tes di `provider_cmd` (Step 4).
- `setup_preserves_existing_project_files` tetap.

- [ ] **Step 8: Jalankan tes CLI dan commit**

Run: `cargo test -p nonius-cli`
Expected: PASS (termasuk `setup_preserves_existing_project_files`).

```bash
git add frontends/cli/src/main.rs frontends/cli/src/provider_cmd.rs frontends/cli/src/setup_cmd.rs
git commit -m "feat(cli): add provider command with model discovery"
```

---

### Task 6: State machine dialog provider di TUI

**Files:**
- Create: `frontends/tui/src/provider_dialog.rs`
- Modify: `frontends/tui/src/dialogs.rs` (`render_prompt`, `render_list_with_error`)
- Modify: `frontends/tui/src/lib.rs` (`mod provider_dialog;`)

**Interfaces:**
- Consumes: `crate::dialogs::{DialogState, render_list, render_list_with_error, render_prompt}`, `crate::keymap::KeyAction`, `crate::theme::Theme`, `nonius_core::{AddProviderRequest, Credential, Preset, PRESETS, ProviderChoice}`, `nonius_core::provider_setup::{chat_base, validate_model_id}`.
- Produces:
  - `pub enum ProviderDialogAction { None, DiscoverProvider { request: AddProviderRequest }, DiscoverSaved { provider_id: String }, SaveProvider { request: AddProviderRequest, model: String }, SaveModel { provider_id: String, model: String }, Cancel }` (`Clone, Debug, PartialEq, Eq`)
  - `pub struct ProviderDialog`
  - `ProviderDialog::new_add_provider() -> Self`
  - `ProviderDialog::new_add_model(providers: Vec<ProviderChoice>) -> Self`
  - `ProviderDialog::handle_key(&mut self, action: KeyAction) -> ProviderDialogAction`
  - `ProviderDialog::show_models(&mut self, models: Vec<String>)`
  - `ProviderDialog::show_detection_error(&mut self, message: String)`
  - `ProviderDialog::save_failed(&mut self, message: String)`
  - `ProviderDialog::render(&self, frame: &mut Frame, area: Rect, theme: &Theme)`
  - `dialogs::render_prompt(frame, area, title, hint, value, masked, error, theme)`
  - `dialogs::render_list_with_error(frame, area, title, hint, items, selected, error, theme)`

State internal: `Step { Preset, Endpoint, Key, Detecting, Model, ManualModel, Provider }`, `Pending { request: AddProviderRequest }` atau `PendingSaved { provider_id }`, `models: Vec<String>`, `text: String`, `list: DialogState`, `choices: Vec<ProviderChoice>`, `error: Option<String>`.

- [ ] **Step 1: Tulis tes transisi yang gagal**

```rust
#[test]
fn preset_selection_advances_to_a_key_prompt_for_builtin_providers() {
    let mut dialog = ProviderDialog::new_add_provider();
    assert_eq!(dialog.handle_key(KeyAction::Newline), ProviderDialogAction::None);
    // preset pertama OpenAI → langkah Key; ketik key lalu Enter → DiscoverProvider { request.credential == Credential::Key(..) }
}

#[test]
fn ollama_skips_the_key_prompt_and_discovers_immediately() {
    // Down 3 kali → Ollama; Enter → DiscoverProvider dengan Credential::Existing
}

#[test]
fn custom_selection_asks_for_an_endpoint_first() {
    let mut dialog = ProviderDialog::new_add_provider();
    // Down 4 kali → Custom; Enter; ketik endpoint; Enter; assert langkah Key (belum discover)
    // endpoint "not-a-url" → tetap di Endpoint + error
}

#[test]
fn empty_or_failed_discovery_switches_to_manual_model_entry() {
    let mut dialog = ProviderDialog::new_add_provider();
    // ... sampai Detecting; show_models(vec![]) → ManualModel
    // show_detection_error("blocked") pada dialog yang sudah di Detecting → ManualModel + error
}

#[test]
fn model_selection_requests_a_save_with_the_original_request() { /* SaveProvider { request.credential == Credential::Key, model } */ }

#[test]
fn manual_model_entry_requests_a_save_and_rejects_blank_ids() { /* pilih "Enter a model ID manually…", kosong → error; isi → Save */ }

#[test]
fn escape_cancels_without_a_save() { assert_eq!(dialog.handle_key(KeyAction::Escape), ProviderDialogAction::Cancel); }

#[test]
fn add_model_mode_requests_saved_provider_discovery() { /* new_add_model(choices); Enter → DiscoverSaved { provider_id } */ }
```

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-tui provider_dialog::tests::escape_cancels_without_a_save`
Expected: FAIL — modul belum ada.

- [ ] **Step 3: Implementasikan state machine**

- Key yang diterima: `Insert(c)` menambah `text`, `Backspace` menghapus, `Newline`/`Submit` submit, `Up`/`Down` navigasi list, `Escape`/`ControlC` → `Cancel`.
- `Detecting` mengabaikan semua key kecuali Escape/ControlC.
- Daftar preset = `PRESETS`; label memakai `Preset::label()` ("OpenAI", "Anthropic", "Google Gemini", "Ollama (local)", "Custom endpoint (OpenAI-compatible)").
- Endpoint Custom divalidasi dengan `chat_base(Preset::Custom, Some(input))`; error ditampilkan dan langkah tidak maju.
- Key kosong/whitespace ditolak untuk preset non-Ollama.
- Daftar model = `models` + satu entri `"Enter a model ID manually…"`; memilih entri itu berpindah ke `ManualModel` dengan `text` kosong.
- `show_models` kosong → `ManualModel` + error `"The endpoint returned no chat models; enter a model ID."`.
- `show_detection_error` → `ManualModel` + error asli.
- `save_failed` menyimpan error pada langkah Model/ManualModel yang sedang aktif dan mempertahankan `models`.
- `new_add_model` dengan `providers` kosong tidak dipanggil (App menolak lebih dulu).

- [ ] **Step 4: Implementasikan render**

- `dialogs::render_prompt`: kotak tengah lebar 72%, satu baris nilai (masked → `•` per karakter + `▏`), hint di atas, error di bawah (gaya `theme.notice`).
- `dialogs::render_list_with_error` memanggil `render_list` lalu menggambar baris error tambahan; `render_list` tetap ada dan menjadi pembungkus dengan `error: None`.
- `ProviderDialog::render` memilih list/prompt sesuai langkah; judul: "Provider", "Provider endpoint", "API key", "Models", "Saved provider", "Detecting models".

- [ ] **Step 5: Tambahkan tes render tanpa panic dan masking**

```rust
#[test]
fn renders_every_step_with_a_test_backend() {
    // TestBackend 80x24; render dialog pada tiap langkah (Preset, Endpoint, Key, Detecting, Model, ManualModel, Provider)
}

#[test]
fn masks_the_api_key_in_the_backend_buffer() {
    // isi key "sk-secret"; render; assert buffer tidak memuat "sk-secret" dan memuat '•'
}
```

Run: `cargo test -p nonius-tui provider_dialog`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add frontends/tui/src/lib.rs frontends/tui/src/dialogs.rs frontends/tui/src/provider_dialog.rs
git commit -m "feat(tui): add provider setup dialog state machine"
```

---

### Task 7: Wiring TUI `/provider`, `/model → Add model…`, dan `&mut Core`

**Files:**
- Modify: `frontends/tui/src/lib.rs`
- Modify: `frontends/tui/src/app.rs`
- Modify: `frontends/tui/src/model_picker.rs`
- Test: `frontends/tui/src/app.rs` (`mod tests`), `frontends/tui/src/model_picker.rs`

**Interfaces:**
- Consumes: `ProviderDialog`, `ProviderDialogAction`, `nonius_core::{DiscoveryTarget, AddProviderRequest, Credential, provider_setup::{discover_target, target_for_request}}`.
- Produces:
  - `AppAction::Provider(ProviderDialogAction)` dan `AppAction::AddModel`
  - `App::open_add_provider()`, `App::open_add_model(providers: Vec<ProviderChoice>)`, `App::provider_dialog_active()`, `App::provider_dialog_insert_text(&str)`, `App::provider_detection_started() -> u64`, `App::provider_task_finished(request_id, result)`, `App::provider_saved(model)`, `App::provider_save_failed(message)`, `App::close_provider_dialog()`
  - `model_picker::ADD_MODEL_ENTRY: &str = "Add model…";`
  - `struct ProviderTaskResult { request_id: u64, result: Result<Vec<String>, String> }`
  - `run_loop`, `dispatch_input_actions`, `dispatch_action` memakai `&mut nonius_core::Core` dan `&mpsc::UnboundedSender<ProviderTaskResult>`.

- [ ] **Step 1: Tulis tes TUI yang gagal**

```rust
#[test]
fn provider_command_opens_the_dialog() {
    let mut app = App::new();
    app.open_add_provider();
    assert!(app.provider_dialog_active());
    assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
    assert!(!app.provider_dialog_active());
}

#[test]
fn model_picker_offers_add_model_and_returns_the_add_action() {
    let mut app = App::new();
    app.open_model_picker(vec!["alpha".into(), model_picker::ADD_MODEL_ENTRY.into()], "alpha");
    assert_eq!(app.handle_key(key(KeyCode::Down)), AppAction::None);
    assert_eq!(app.handle_key(key(KeyCode::Enter)), AppAction::AddModel);
}

#[test]
fn add_model_dialog_requires_at_least_one_saved_provider() {
    let mut app = App::new();
    app.open_add_model(Vec::new());
    assert!(!app.provider_dialog_active());
}

#[test]
fn stale_discovery_results_are_ignored() {
    let mut app = App::new();
    app.open_add_provider();
    let first = app.provider_detection_started();
    app.close_provider_dialog();
    app.open_add_provider();
    let second = app.provider_detection_started();
    assert_ne!(first, second);
    app.provider_task_finished(first, Ok(vec!["old".into()]));
    // dialog tetap di langkah Preset; hasil request lama tidak dipakai
}
```

Gunakan helper `key()` yang sudah ada di `app.rs` tests.

- [ ] **Step 2: Jalankan dan pastikan gagal**

Run: `cargo test -p nonius-tui model_picker_offers_add_model_and_returns_the_add_action`
Expected: FAIL — `ADD_MODEL_ENTRY`/`AddModel` belum ada.

- [ ] **Step 3: Tambahkan state dan routing di `App`**

- Field `provider_dialog: Option<ProviderDialog>` dan `provider_request_id: u64`; render di akhir `App::render`.
- Di `handle_key_with_picker_trigger`, **segera setelah cek `KeyEventKind` dan sebelum logika Ctrl+C/approval/picker**:
  ```rust
  if self.provider_dialog.is_some() {
      let Some(action) = keymap::map_key(key, SubmitKey::default()) else {
          return AppAction::None;
      };
      return self.handle_provider_dialog_key(action);
  }
  ```
- `handle_provider_dialog_key`: `Cancel` menutup dialog dan mengembalikan `AppAction::None`; lainnya `AppAction::Provider(action)`.
- Di `dispatch_input_actions`, cek `core.should_open_file_picker`/`should_open_command_picker` hanya bila `!app.provider_dialog_active()`; jangan biarkan `/` atau `@` membuka picker saat dialog endpoint/key aktif. `InputAction::Mouse` juga diabaikan saat dialog aktif supaya klik tidak mengubah input di belakang dialog. `InputAction::Paste` saat dialog aktif diteruskan ke `App::provider_dialog_insert_text` (buang `\r`/`\n`) sehingga endpoint/API key bisa ditempel; di luar dialog tetap masuk ke input utama.
- `open_add_provider` menutup model/session picker yang mungkin terbuka sebelum memasang dialog.
- `open_add_model` menolak daftar kosong dengan `input_error("No providers are configured.")`.
- `provider_detection_started` menaikkan `provider_request_id` dan mengembalikannya.
- `provider_task_finished(id, result)`: abaikan bila `id != provider_request_id` atau dialog tidak aktif; `Ok(models)` → `show_models`; `Err` → `show_detection_error`.
- `provider_saved` menutup dialog + `push_notice(format!("Added model {model}."))`.
- `provider_save_failed` meneruskan pesan ke dialog (tetap terbuka).

- [ ] **Step 4: Tambahkan command `/provider` dan sentinel `/model`**

- `TUI_COMMANDS` tambah `("provider", "Add a provider endpoint and detect its models")`.
- `run_tui_command` arm `"provider"` → `app.open_add_provider()`.
- `"model" | "models"`: `let mut models = core.available_models(); models.push(ADD_MODEL_ENTRY.into()); app.open_model_picker(models, session.model_id())`.
- `handle_model_picker_key`: bila model == `ADD_MODEL_ENTRY` → tutup `model_picker` lalu kembalikan `AppAction::AddModel`.

- [ ] **Step 5: Wiring dispatch async**

Ubah `run` menjadi `let mut core = ...`, dan `run_loop`, `dispatch_input_actions`, `dispatch_action` menerima `core: &mut nonius_core::Core` serta `provider_results: &mpsc::UnboundedSender<ProviderTaskResult>`.

Di `run_loop`, buat channel dan tambahkan cabang select:

```rust
let (provider_tx, mut provider_rx) = mpsc::unbounded_channel::<ProviderTaskResult>();
// ...
result = provider_rx.recv() => {
    if let Some(result) = result {
        app.provider_task_finished(result.request_id, result.result);
    }
}
```

Faktorkan perpindahan sesi:

```rust
async fn switch_model(
    core: &mut nonius_core::Core,
    app: &mut App,
    session: &mut nonius_core::CoreSession,
    events: &mut broadcast::Receiver<Event>,
    model: &str,
) -> Result<()> {
    // logika AppAction::SwitchModel yang sekarang, termasuk model_switched
}
```

Arm baru di `dispatch_action`:

```rust
AppAction::AddModel => app.open_add_model(core.configured_providers()),
AppAction::Provider(action) => match action {
    ProviderDialogAction::DiscoverProvider { request } => {
        let request_id = app.provider_detection_started();
        let key = match &request.credential {
            Credential::Key(key) => Some(key.clone()),
            _ => None,
        };
        let target = nonius_core::provider_setup::target_for_request(&request, key);
        let sender = provider_results.clone();
        tokio::spawn(async move {
            let result = nonius_core::provider_setup::discover_target(target)
                .await
                .map_err(|error| error.to_string());
            let _ = sender.send(ProviderTaskResult { request_id, result });
        });
    }
    ProviderDialogAction::DiscoverSaved { provider_id } => {
        match core.provider_discovery_target(&provider_id) {
            Ok(target) => {
                let request_id = app.provider_detection_started();
                let sender = provider_results.clone();
                tokio::spawn(async move {
                    let result = nonius_core::provider_setup::discover_target(target)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = sender.send(ProviderTaskResult { request_id, result });
                });
            }
            Err(error) => app.provider_task_finished(app.provider_detection_started(), Err(error.to_string())),
        }
    }
    ProviderDialogAction::SaveProvider { request, model } => {
        match core.add_provider(&request, &model) {
            Ok(outcome) => {
                app.provider_saved(&model);
                for warning in &outcome.warnings { app.push_notice(warning.clone()); }
                switch_model(core, app, session, events, &model).await?;
            }
            Err(error) => app.provider_save_failed(error.to_string()),
        }
    }
    ProviderDialogAction::SaveModel { provider_id, model } => {
        match core.add_model_from_provider(&provider_id, &model) {
            Ok(()) => {
                app.provider_saved(&model);
                switch_model(core, app, session, events, &model).await?;
            }
            Err(error) => app.provider_save_failed(error.to_string()),
        }
    }
    ProviderDialogAction::None | ProviderDialogAction::Cancel => {}
}
```

`AppAction::SwitchModel` memakai `switch_model`.

- [ ] **Step 6: Jalankan tes TUI dan commit**

Run: `cargo test -p nonius-tui`
Expected: PASS (49 tes lama + tes baru).

```bash
git add frontends/tui/src/lib.rs frontends/tui/src/app.rs frontends/tui/src/model_picker.rs
git commit -m "feat(tui): wire provider discovery and model adding flows"
```

---

### Task 8: Dokumentasi dan verifikasi akhir

**Files:**
- Modify: `docs/CONFIGURATION.md`
- Modify: `docs/FEATURES.md`
- Modify: `docs/KEYBINDINGS.md`
- Modify: `docs/DESIGN_DECISIONS.md` (entri 63)
- Modify: `docs/ARCHITECTURE.md`
- Modify: `docs/STATUS.md`
- Modify: `docs/ROADMAP.md`
- Modify: `frontends/cli/templates/setup-options.toml`

**Interfaces:**
- Consumes: perilaku yang sudah diimplementasikan Task 1–7.
- Produces: dokumentasi yang cocok dengan perilaku nyata.

- [ ] **Step 1: Perbarui `docs/CONFIGURATION.md`**

Ganti paragraf `nonius setup` dengan:
- `nonius setup` interaktif: pilih provider → endpoint kustom → API key (kecuali Ollama) → deteksi model → pilih model.
- `nonius setup --model <id>` tetap setup proyek Ollama tanpa prompt.
- `nonius provider add` dengan flag `--provider`, `--endpoint`, `--id`, `--model`, `--key-stdin`, `--key-env`; mode non-interaktif wajib `--provider` dan `--model`; kredensial wajib untuk selain Ollama.
- Contoh `nonius provider add --provider custom --endpoint https://router.example/v1 --key-stdin --model <id>`.
- Tabel endpoint daftar model: OpenAI `GET {base}/models`, Anthropic `GET {base}/v1/models?limit=1000`, Gemini `GET .../v1beta/models?pageSize=1000`, Ollama `GET {base}/api/tags`.
- Aturan normalisasi Base URL (termasuk default endpoint yang tidak ditulis) dan filter model non-chat. Endpoint Gemini yang diisi pengguna harus endpoint kompatibel OpenAI (mis. `https://gateway.example/v1`); endpoint native `.../v1beta` tidak dipakai adapter chat.
- ID provider kustom: slug host, `--id` eksplisit, konflik endpoint berbeda → gagal.
- Key: keyring default, `api_key_env` bila memilih env; key tidak ditulis ke TOML; `--key-env` menghapus `api_key_keyring`.
- Konflik dan preflight: perintah gagal sebelum menulis bila model/provider bertabrakan atau `NONIUS_PROVIDER`/profil memaku provider lain; `NONIUS_MODEL`/default proyek yang menunjuk model lain memberi peringatan.

- [ ] **Step 2: Perbarui `FEATURES`, `KEYBINDINGS`, `TEMPLATE`**

- `FEATURES.md`: baris fitur baru "deteksi model otomatis + setup provider dari CLI/TUI" beserta path modul.
- `KEYBINDINGS.md`: tambah `/provider` dan "Add model…" pada tabel picker model; catatan Esc/Ctrl+C membatalkan dialog.
- `setup-options.toml`: tambahkan contoh `[providers.custom]` dengan `base_url` + `api_key_env` **sebagai komentar** (template ini di-append ke config hasil setup, jadi tidak boleh berisi TOML aktif), dan komentar bahwa model bisa ditambahkan lewat `/model`.

- [ ] **Step 3: Tambah `DESIGN_DECISIONS.md` entri 63**

```markdown
63. **10 Des 2026 — Setup provider mendeteksi model lewat endpoint, bukan input manual.**
    Endpoint Custom selalu kompatibel OpenAI; Anthropic/Gemini/Ollama memakai preset. Penulisan config
    memakai `toml_edit` + preflight config gabungan, key hanya di keyring/env, dan `Core` memuat ulang
    router setelah penyimpanan supaya sesi TUI tidak perlu restart. Deteksi TUI berjalan di task terpisah
    agar Esc tetap responsif. Alternatif ditolak: field flavor baru di config (memperluas skema/router
    untuk kasus jarang) dan menulis ulang seluruh TOML (menghapus komentar pengguna).
```

- [ ] **Step 4: Perbarui `ARCHITECTURE.md`**

Tambahkan kontrak:
- `discovery` hanya membaca `GET /models`-style; tidak menyimpan state; satu halaman 1000 entri.
- `update` merencanakan lalu menulis atomik; preflight memakai `ConfigLoader::load_with_overrides`.
- `Core::add_provider`/`add_model_from_provider` memuat ulang config + router; field lain (tools/MCP/hooks) tidak dirakit ulang.
- Deteksi TUI berjalan di `tokio::spawn` dan hasilnya dikirim lewat channel dengan `request_id`; hasil usang diabaikan.

- [ ] **Step 5: Perbarui `STATUS.md` dan `ROADMAP.md`**

- `STATUS.md`: perbarui tanggal, paragraf fitur, dan total tes. Baseline 530; tambahkan selisih jumlah tes dari hasil `cargo test -p nonius-config -p nonius-provider -p nonius-core -p nonius-cli -p nonius-tui` sebelum dan sesudah perubahan. Catat bahwa verifikasi manual dengan key asli OpenAI/Anthropic/Gemini belum dijalankan di CI.
- `ROADMAP.md`: tandai butir provider/setup yang sekarang selesai; tambahkan batas: proxy yang hanya berbicara protokol Anthropic tidak didukung alur Custom (tetap manual di TOML), dan paginasi katalog model di atas 1000 entri belum diikuti.

- [ ] **Step 6: Jalankan verifikasi penuh yang tersedia**

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
just platforms
cargo test -p nonius-config
cargo test -p nonius-provider
cargo test -p nonius-core
cargo test -p nonius-cli
cargo test -p nonius-tui
```

Expected: semua PASS/bersih. Jangan menjalankan `cargo test --workspace` di mesin ini.

- [ ] **Step 7: Commit**

```bash
git add docs frontends/cli/templates/setup-options.toml
git commit -m "docs: document provider setup and model discovery"
```
