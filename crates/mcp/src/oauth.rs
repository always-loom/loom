//! OAuth 2.1 (authorization code + PKCE, DCR) untuk server MCP remote.
//!
//! Kredensial disimpan per server sebagai file JSON 0600 di bawah
//! `<LOOM_HOME>/mcp-oauth/`, terikat pada URL server dan issuer OAuth yang
//! menerbitkan token. Token tidak pernah disimpan di konfigurasi atau dicetak.

use async_trait::async_trait;
use fs4::FileExt;
use loom_config::McpServerConfig;
use loom_protocol::{LoomError, Result};
use rmcp::transport::auth::{
    AuthError, AuthorizationRequest, CredentialRefreshGuard, CredentialStore, OAuthHttpClient,
    OAuthState, StoredCredentials,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

/// Versi format berkas kredensial. Naik hanya bila bentuk field berubah.
const STORE_VERSION: u32 = 1;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Penyimpanan kredensial OAuth untuk satu server MCP.
///
/// Bukan `Clone` isinya yang digandakan; semua operasi membaca/menulis berkas
/// secara atomik, jadi dua proses Loom dapat memakai instance berbeda secara aman.
#[derive(Clone)]
pub struct OAuthStore {
    root: PathBuf,
    server: String,
    url: String,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    url: String,
    credentials: StoredCredentials,
}

impl OAuthStore {
    /// Buat penyimpanan untuk `server` pada URL `url` di bawah `root`.
    pub fn new(
        root: impl Into<PathBuf>,
        server: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        Self {
            root: root.into(),
            server: server.into(),
            url: url.into(),
        }
    }

    /// Path berkas kredensial (nama server di-encode hex agar aman di semua OS).
    pub fn file_path(&self) -> PathBuf {
        self.root
            .join(format!("{}.json", encode_name(&self.server)))
    }

    /// Path lock lintas proses untuk refresh token.
    pub fn lock_path(&self) -> PathBuf {
        self.root
            .join(format!("{}.lock", encode_name(&self.server)))
    }

    /// Cek cepat apakah kredensial berlaku dan memuat access token, tanpa jaringan.
    pub async fn has_credentials(&self) -> bool {
        matches!(
            self.read_credentials().await.ok().flatten(),
            Some(credentials) if credentials.token_response.is_some()
        )
    }

    /// Jalankan `f` di thread blocking sambil memegang lock eksklusif file.
    async fn acquire_guard(
        &self,
    ) -> std::result::Result<Option<CredentialRefreshGuard>, AuthError> {
        let path = self.lock_path();
        let guard = tokio::task::spawn_blocking(
            move || -> std::result::Result<CredentialRefreshGuard, AuthError> {
                let file = OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&path)
                    .map_err(|error| AuthError::CredentialStoreError(error.to_string()))?;
                FileExt::lock(&file)
                    .map_err(|error| AuthError::CredentialStoreError(error.to_string()))?;
                Ok(CredentialRefreshGuard::new(file))
            },
        )
        .await
        .map_err(|error| AuthError::CredentialStoreError(error.to_string()))??;
        Ok(Some(guard))
    }

    async fn read_credentials(&self) -> std::result::Result<Option<StoredCredentials>, AuthError> {
        let raw = match fs::read(self.file_path()) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(AuthError::CredentialStoreError(error.to_string())),
        };
        let stored: StoredFile = match serde_json::from_slice(&raw) {
            Ok(stored) => stored,
            // Berkas rusak atau setengah ditulis dianggap tidak ada; jangan
            // membeberkan isinya di pesan error.
            Err(_) => return Ok(None),
        };
        if stored.version != STORE_VERSION || stored.url != self.url {
            return Ok(None);
        }
        Ok(Some(stored.credentials))
    }

    async fn write_credentials(
        &self,
        credentials: StoredCredentials,
    ) -> std::result::Result<(), AuthError> {
        fs::create_dir_all(&self.root)
            .map_err(|error| AuthError::CredentialStoreError(error.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700));
        }

        let file = StoredFile {
            version: STORE_VERSION,
            url: self.url.clone(),
            credentials,
        };
        let payload = serde_json::to_vec(&file)
            .map_err(|error| AuthError::CredentialStoreError(error.to_string()))?;
        let temp = self.root.join(format!(
            ".{}.{}.{}.tmp",
            encode_name(&self.server),
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));

        let write = (|| -> io::Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp)?;
            file.write_all(&payload)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, self.file_path())
        })();

        if let Err(error) = write {
            let _ = fs::remove_file(&temp);
            return Err(AuthError::CredentialStoreError(error.to_string()));
        }
        Ok(())
    }

    async fn remove_credentials(&self) -> std::result::Result<(), AuthError> {
        match fs::remove_file(self.file_path()) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(AuthError::CredentialStoreError(error.to_string())),
        }
        // Lock hanya milik proses yang sedang refresh; hapus terbaik-effort.
        let _ = fs::remove_file(self.lock_path());
        Ok(())
    }
}

impl fmt::Debug for OAuthStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OAuthStore")
            .field("server", &self.server)
            .field("root", &self.root)
            .finish()
    }
}

#[async_trait]
impl CredentialStore for OAuthStore {
    async fn load(&self) -> std::result::Result<Option<StoredCredentials>, AuthError> {
        self.read_credentials().await
    }

    async fn save(&self, credentials: StoredCredentials) -> std::result::Result<(), AuthError> {
        self.write_credentials(credentials).await
    }

    async fn clear(&self) -> std::result::Result<(), AuthError> {
        self.remove_credentials().await
    }

    async fn acquire_refresh_guard(
        &self,
    ) -> std::result::Result<Option<CredentialRefreshGuard>, AuthError> {
        self.acquire_guard().await
    }

    /// Bersihkan kredensial bila authorization server menolak refresh token
    /// secara definitif, asalkan isi berkas masih milik kredensial yang ditolak.
    async fn on_refresh_token_rejected(
        &self,
        credentials: &StoredCredentials,
    ) -> std::result::Result<(), AuthError> {
        let current = match self.read_credentials().await {
            Ok(current) => current,
            // Jangan menghapus kredensial lain hanya karena hook gagal dibaca.
            Err(_) => return Ok(()),
        };
        let still_current = current.as_ref().is_some_and(|current| {
            current.client_id == credentials.client_id
                && current.token_received_at == credentials.token_received_at
        });
        if still_current {
            self.remove_credentials().await?;
        }
        Ok(())
    }
}

impl OAuthStore {
    /// Cek cepat (tanpa jaringan) apakah server punya kredensial yang bisa dipakai.
    pub async fn credentials_available(root: &Path, server: &str, url: &str) -> bool {
        OAuthStore::new(root, server, url).has_credentials().await
    }
}

/// Target yang divalidasi untuk login.
#[derive(Debug, Clone)]
pub struct LoginTarget {
    pub server: String,
    pub url: String,
}

/// Validasi konfigurasi sebelum membuka browser.
pub fn prepare_login(server: &str, config: &McpServerConfig) -> Result<LoginTarget> {
    let Some(url) = config.url.as_deref().filter(|url| !url.trim().is_empty()) else {
        return Err(LoomError::Config(format!(
            "MCP server '{server}' uses stdio; OAuth applies to url servers"
        )));
    };
    if config.bearer_token_env.is_some() || config.bearer_token().is_some() {
        return Err(LoomError::Config(format!(
            "MCP server '{server}' uses static credentials; OAuth is only for servers without a bearer token"
        )));
    }
    if config
        .headers
        .keys()
        .any(|header| header.eq_ignore_ascii_case("authorization"))
    {
        return Err(LoomError::Config(format!(
            "MCP server '{server}' uses a static Authorization header; OAuth is only for servers without one"
        )));
    }

    let parsed = Url::parse(url).map_err(|error| {
        LoomError::Config(format!(
            "MCP server '{server}' has an invalid OAuth URL: {error}"
        ))
    })?;
    let allowed = parsed.scheme() == "https" || (parsed.scheme() == "http" && is_loopback(&parsed));
    if !allowed {
        return Err(LoomError::Config(format!(
            "MCP server '{server}' requires https (or http:// loopback) for OAuth"
        )));
    }

    Ok(LoginTarget {
        server: server.to_string(),
        url: url.to_string(),
    })
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(domain)) => domain == "localhost" || domain.ends_with(".localhost"),
        None => false,
    }
}

fn encode_name(name: &str) -> String {
    name.bytes().map(|byte| format!("{byte:02x}")).collect()
}

/// Menunggu callback OAuth di loopback.
pub struct CallbackListener {
    redirect_uri: String,
    listener: TcpListener,
}

impl CallbackListener {
    /// Ikat port loopback episodik dan bangun redirect URI-nya.
    pub async fn bind() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|error| {
            LoomError::Internal(format!(
                "failed to bind the OAuth callback listener: {error}"
            ))
        })?;
        let port = listener
            .local_addr()
            .map_err(|error| {
                LoomError::Internal(format!("failed to read the OAuth callback port: {error}"))
            })?
            .port();
        Ok(Self {
            redirect_uri: format!("http://127.0.0.1:{port}/callback"),
            listener,
        })
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Tunggu satu callback yang valid, maksimal 5 menit, atau sampai batal.
    pub async fn wait(self, cancel: &CancellationToken) -> Result<String> {
        self.wait_with_timeout(Duration::from_secs(300), cancel)
            .await
    }

    /// Versi dengan batas waktu tetap, untuk tes dan kustomisasi.
    pub async fn wait_with_timeout(
        self,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let Self {
            redirect_uri,
            listener,
        } = self;
        tokio::select! {
            _ = cancel.cancelled() => Err(LoomError::Cancelled),
            result = tokio::time::timeout(
                timeout,
                accept_callback(listener, redirect_uri.clone()),
            ) => match result {
                Ok(result) => result,
                Err(_) => Err(LoomError::Network(format!(
                    "timed out waiting for the OAuth callback at {redirect_uri}"
                ))),
            },
        }
    }
}

async fn accept_callback(listener: TcpListener, redirect_uri: String) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|error| {
            LoomError::Internal(format!("failed to accept the OAuth callback: {error}"))
        })?;
        let mut buffer = [0u8; 8192];
        let read = stream.read(&mut buffer).await.map_err(|error| {
            LoomError::Internal(format!("failed to read the OAuth callback: {error}"))
        })?;
        if read == 0 {
            continue;
        }
        let request = String::from_utf8_lossy(&buffer[..read]);
        let target = request.split_whitespace().nth(1).unwrap_or("");
        let path = target.split('?').next().unwrap_or("");
        if path != "/callback" {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
            continue;
        }

        let body = "Login selesai. Anda bisa menutup tab ini.";
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        return Ok(format!("{redirect_uri}{target}"));
    }
}

/// Login yang sedang berjalan, sebelum kredensial tersimpan.
pub struct PendingLogin {
    server: String,
    redirect_uri: String,
    auth_url: String,
    state: OAuthState,
}

impl PendingLogin {
    pub fn auth_url(&self) -> &str {
        &self.auth_url
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }
}

impl fmt::Debug for PendingLogin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingLogin")
            .field("server", &self.server)
            .field("redirect_uri", &self.redirect_uri)
            .finish()
    }
}

pub async fn begin_login(
    target: &LoginTarget,
    store: OAuthStore,
    redirect_uri: String,
) -> Result<PendingLogin> {
    begin_login_with_client(target, store, redirect_uri, None).await
}

pub(crate) async fn begin_login_with_client(
    target: &LoginTarget,
    store: OAuthStore,
    redirect_uri: String,
    client: Option<std::sync::Arc<dyn OAuthHttpClient>>,
) -> Result<PendingLogin> {
    let mut state = match client {
        Some(client) => OAuthState::new_with_oauth_http_client(target.url.as_str(), client).await,
        None => OAuthState::new(target.url.as_str(), None).await,
    }
    .map_err(|error| auth_error(&target.server, error))?;

    if let OAuthState::Unauthorized(manager) = &mut state {
        manager.set_credential_store(store.clone());
    }

    state
        .start_authorization(
            AuthorizationRequest::new(redirect_uri.clone()).with_client_name("Loom"),
        )
        .await
        .map_err(|error| auth_error(&target.server, error))?;

    let auth_url = match &state {
        OAuthState::Session(session) => session.get_authorization_url().to_string(),
        _ => {
            return Err(LoomError::Internal(
                "OAuth authorization session was not created".into(),
            ))
        }
    };

    Ok(PendingLogin {
        server: target.server.clone(),
        redirect_uri,
        auth_url,
        state,
    })
}

/// Menukar kode callback dan menyimpan kredensial ke `store`.
pub async fn complete_login(mut pending: PendingLogin, callback_url: &str) -> Result<()> {
    let server = pending.server.clone();
    match &mut pending.state {
        OAuthState::Session(session) => {
            session
                .handle_callback_url(callback_url)
                .await
                .map_err(|error| auth_error(&server, error))?;
        }
        _ => {
            return Err(LoomError::Internal(
                "OAuth authorization session is missing".into(),
            ))
        }
    }
    pending
        .state
        .complete_authorization()
        .await
        .map_err(|error| auth_error(&server, error))?;
    Ok(())
}

fn auth_error(server: &str, error: AuthError) -> LoomError {
    LoomError::Network(format!("MCP server '{server}' OAuth failed: {error}"))
}

/// Buka browser untuk `url`; kegagalan tidak berpengaruh karena URL selalu
/// dicetak pemanggil.
pub fn open_browser(url: &str) {
    let _ = webbrowser::open(url);
}

/// Hapus kredensial `server`. Kembalikan `true` bila berkas ada sebelum dihapus.
pub fn logout(root: &Path, server: &str) -> Result<bool> {
    let store = OAuthStore::new(root, server, "");
    let path = store.file_path();
    let existed = path.exists();
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(LoomError::Internal(format!(
                "failed to remove OAuth credentials for '{server}': {error}"
            )))
        }
    }
    let _ = fs::remove_file(store.lock_path());
    Ok(existed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oauth2::TokenResponse;
    use rmcp::transport::auth::{OAuthHttpClientFuture, OAuthHttpRequest};
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    struct TempDir(PathBuf);

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "loom-oauth-test-{}-{id}",
                std::process::id(),
                id = NEXT_TEMP.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn credentials(secret: &str) -> StoredCredentials {
        serde_json::from_value(serde_json::json!({
            "client_id": "loom-test",
            "token_response": {
                "access_token": secret,
                "token_type": "Bearer"
            },
            "granted_scopes": [],
            "token_received_at": null,
            "issuer": null
        }))
        .expect("test credentials")
    }

    fn address(redirect: &str) -> String {
        let url = Url::parse(redirect).unwrap();
        format!(
            "{}:{}",
            url.host_str().unwrap_or("127.0.0.1"),
            url.port().unwrap()
        )
    }

    fn config_with(url: &str) -> McpServerConfig {
        let mut config = McpServerConfig::default();
        config.url = Some(url.to_string());
        config
    }

    #[tokio::test]
    async fn round_trips_credentials_for_the_same_url() {
        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        store.save(credentials("secret")).await.unwrap();
        let loaded = store.load().await.unwrap().unwrap();
        assert_eq!(
            loaded.token_response.unwrap().access_token().secret(),
            "secret"
        );
    }

    #[tokio::test]
    async fn does_not_load_credentials_for_another_url() {
        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        store.save(credentials("secret")).await.unwrap();
        let other = OAuthStore::new(temp.path(), "github", "https://evil.example.com/mcp");
        assert!(other.load().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn treats_corrupt_json_as_absent() {
        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        std::fs::write(store.file_path(), "{not json").unwrap();
        assert!(store.load().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn clear_is_idempotent() {
        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        store.save(credentials("secret")).await.unwrap();
        store.clear().await.unwrap();
        assert!(store.load().await.unwrap().is_none());
        store.clear().await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn creates_private_files_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        store.save(credentials("secret")).await.unwrap();
        let directory = std::fs::metadata(temp.path()).unwrap().permissions().mode() & 0o777;
        let file = std::fs::metadata(store.file_path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(directory, 0o700);
        assert_eq!(file, 0o600);
    }

    #[tokio::test]
    async fn refresh_guard_serializes_access() {
        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        let guard = store.acquire_refresh_guard().await.unwrap().unwrap();

        let blocked = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(store.lock_path())
            .unwrap();
        assert!(fs4::FileExt::try_lock(&blocked).is_err());
        drop(blocked);
        drop(guard);

        let free = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(store.lock_path())
            .unwrap();
        fs4::FileExt::lock(&free).unwrap();
    }

    #[tokio::test]
    async fn debug_redacts_credentials() {
        let temp = TempDir::new();
        let store = OAuthStore::new(temp.path(), "github", "https://mcp.example.com/mcp");
        store.save(credentials("secret-token")).await.unwrap();
        let debug = format!("{store:?}");
        assert!(!debug.contains("secret-token"));
        assert!(!debug.contains("access_token"));
        assert!(!debug.contains("loom-test"));
    }

    #[test]
    fn prepare_login_rejects_stdio_and_static_credentials() {
        let mut stdio = McpServerConfig::default();
        stdio.command = Some("sh".into());
        let error = prepare_login("local", &stdio).unwrap_err();
        assert!(error.to_string().contains("stdio"), "{error}");

        let mut bearer = config_with("https://mcp.example.com/mcp");
        bearer.bearer_token_env = Some("TOKEN".into());
        let error = prepare_login("remote", &bearer).unwrap_err();
        assert!(error.to_string().contains("static"), "{error}");

        let mut header = config_with("https://mcp.example.com/mcp");
        header
            .headers
            .insert("Authorization".into(), "Bearer x".into());
        let error = prepare_login("remote", &header).unwrap_err();
        assert!(error.to_string().contains("static"), "{error}");
    }

    #[test]
    fn prepare_login_rejects_remote_plain_http() {
        let config = config_with("http://192.0.2.10/mcp");
        let error = prepare_login("remote", &config).unwrap_err();
        assert!(error.to_string().contains("https"), "{error}");
    }

    #[test]
    fn prepare_login_accepts_https_and_loopback() {
        assert!(prepare_login("remote", &config_with("https://mcp.example.com/mcp")).is_ok());
        assert!(prepare_login("local", &config_with("http://127.0.0.1:8080/mcp")).is_ok());
        assert!(prepare_login("local", &config_with("http://localhost:8080/mcp")).is_ok());
    }

    #[tokio::test]
    async fn callback_listener_accepts_one_callback() {
        let listener = CallbackListener::bind().await.unwrap();
        let redirect = listener.redirect_uri().to_string();
        let wait = tokio::spawn(async move { listener.wait(&CancellationToken::new()).await });

        let mut client = tokio::net::TcpStream::connect(address(&redirect))
            .await
            .unwrap();
        client
            .write_all(b"GET /callback?code=abc&state=xyz HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        assert!(response.contains("200 OK"), "{response}");

        let callback = wait.await.unwrap().unwrap();
        assert!(callback.contains("code=abc"), "{callback}");
        assert!(callback.contains("state=xyz"), "{callback}");
    }

    #[tokio::test]
    async fn callback_listener_ignores_stray_requests() {
        let listener = CallbackListener::bind().await.unwrap();
        let redirect = listener.redirect_uri().to_string();
        let wait = tokio::spawn(async move { listener.wait(&CancellationToken::new()).await });
        let connect_to = address(&redirect);

        let mut stray = tokio::net::TcpStream::connect(connect_to.as_str())
            .await
            .unwrap();
        stray
            .write_all(b"GET /favicon.ico HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        stray.read_to_string(&mut response).await.unwrap();
        assert!(response.contains("404"), "{response}");
        drop(stray);

        let mut callback = tokio::net::TcpStream::connect(connect_to.as_str())
            .await
            .unwrap();
        callback
            .write_all(b"GET /callback?code=abc&state=xyz HTTP/1.1\r\nhost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        callback.read_to_string(&mut response).await.unwrap();
        assert!(response.contains("200 OK"), "{response}");

        let callback = wait.await.unwrap().unwrap();
        assert!(callback.contains("code=abc"), "{callback}");
    }

    #[tokio::test]
    async fn callback_listener_times_out() {
        let listener = CallbackListener::bind().await.unwrap();
        let error = listener
            .wait_with_timeout(Duration::from_millis(100), &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error}");
    }

    struct FakeOAuthClient;

    impl FakeOAuthClient {
        fn response(uri: &str) -> http::Response<Vec<u8>> {
            let body = if uri.contains("oauth-protected-resource") {
                serde_json::json!({
                    "resource": "https://mcp.example.com/mcp",
                    "authorization_servers": ["https://auth.example.com"]
                })
            } else if uri.contains("oauth-authorization-server") {
                serde_json::json!({
                    "issuer": "https://auth.example.com",
                    "authorization_endpoint": "https://auth.example.com/authorize",
                    "token_endpoint": "https://auth.example.com/token",
                    "registration_endpoint": "https://auth.example.com/register",
                    "response_types_supported": ["code"],
                    "code_challenge_methods_supported": ["S256"]
                })
            } else if uri.ends_with("/register") {
                serde_json::json!({
                    "client_id": "loom-test",
                    "redirect_uris": ["http://127.0.0.1:41237/callback"]
                })
            } else if uri.ends_with("/token") {
                serde_json::json!({
                    "access_token": "access-token",
                    "refresh_token": "refresh-token",
                    "token_type": "Bearer",
                    "expires_in": 3600
                })
            } else {
                serde_json::json!({})
            };
            http::Response::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(serde_json::to_vec(&body).unwrap())
                .unwrap()
        }
    }

    impl OAuthHttpClient for FakeOAuthClient {
        fn execute(&self, request: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
            Box::pin(async move {
                let uri = request.request.uri().to_string();
                Ok(FakeOAuthClient::response(&uri))
            })
        }
    }

    #[tokio::test]
    async fn begin_and_complete_store_tokens() {
        let temp = TempDir::new();
        let target = LoginTarget {
            server: "github".into(),
            url: "https://mcp.example.com/mcp".into(),
        };
        let store = OAuthStore::new(temp.path(), "github", &target.url);
        let check = store.clone();
        let pending = begin_login_with_client(
            &target,
            store,
            "http://127.0.0.1:41237/callback".into(),
            Some(std::sync::Arc::new(FakeOAuthClient)),
        )
        .await
        .unwrap();

        let url = Url::parse(pending.auth_url()).unwrap();
        let state = url
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map(|(_, value)| value.to_string())
            .unwrap();
        let callback = format!("{}?code=test-code&state={state}", pending.redirect_uri());
        complete_login(pending, &callback).await.unwrap();

        let loaded = check.load().await.unwrap().unwrap();
        assert_eq!(
            loaded.token_response.unwrap().access_token().secret(),
            "access-token"
        );
    }

    #[tokio::test]
    async fn complete_login_rejects_a_callback_without_state() {
        let temp = TempDir::new();
        let target = LoginTarget {
            server: "github".into(),
            url: "https://mcp.example.com/mcp".into(),
        };
        let store = OAuthStore::new(temp.path(), "github", &target.url);
        let check = store.clone();
        let pending = begin_login_with_client(
            &target,
            store,
            "http://127.0.0.1:41237/callback".into(),
            Some(std::sync::Arc::new(FakeOAuthClient)),
        )
        .await
        .unwrap();

        let error = complete_login(pending, "https://app.example/callback?code=x")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("state"), "{error}");
        assert!(check.load().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn logout_reports_whether_credentials_existed() {
        let temp = TempDir::new();
        let root = temp.path();
        assert!(!logout(root, "github").unwrap());

        let store = OAuthStore::new(root, "github", "https://mcp.example.com/mcp");
        store.save(credentials("secret")).await.unwrap();
        assert!(logout(root, "github").unwrap());
        assert!(!logout(root, "github").unwrap());
    }
}
