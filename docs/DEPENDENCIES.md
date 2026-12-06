# Dependensi

Kebijakan: **selalu versi stabil terbaru**; jangan pin `=` (lihat `prompt.md` §9). Gunakan `just deps`
(`scripts/check_deps.sh`) dan `just update` (`cargo update` + tes).

Terverifikasi 6 Des 2026 dengan Rust 1.100.1: tokio 1.54.1, tokio-util 0.7.20, serde 1.0.229,
serde_json 1.0.154, thiserror 2.0.21, async-trait 0.1.92, rusqlite 0.43 (bundled),
rmcp 3.12.1, command-group 5.0.1, fs4 1.1.1, webbrowser 1.2.8.

`rmcp` dipakai untuk MCP: feature `client` + `transport-async-rw` + `transport-streamable-http-client-reqwest`
`auth` di produksi, dan feature `server` hanya sebagai dev-dependency untuk server in-memory pada tes.
Fitur `auth` membawa `oauth2` dan tipe `CredentialStore`/`AuthorizationManager` yang dipakai oleh
`loom-mcp/src/oauth.rs`; `oauth2` 5.0.0 juga muncul sebagai dev-dependency (tanpa fitur TLS) agar tes
orkestrasi OAuth bisa membaca access token tanpa dependensi produksi tambahan.
`command-group` (feature `with-tokio`) mempertahankan process group Unix / Job Object Windows agar
pembatalan membunuh seluruh pohon proses. Transport HTTP memakai `reqwest` 0.13 (rustls) yang sudah ada
di workspace; `url` 2.5.9 memvalidasi endpoint dan `http` 1.6.0 memvalidasi nama/nilai header di
`loom-config`. `fs4` (fitur `tokio`) menyediakan lock eksklusif lintas proses untuk refresh token,
dan `webbrowser` 1.2 membuka URL login (kegagalannya diabaikan karena URL selalu dicetak).

Kandidat untuk tugas mendatang (cek versi terbaru dulu dengan `cargo search`):
reqwest, clap, ratatui, crossterm, arboard, base64, image, infer, pdf-extract/lopdf, calamine, zip,
quick-xml, keyring, notify, ignore, walkdir, similar, tracing, tracing-subscriber,
tracing-appender, axum, lsp-types, git2, wasmtime (opsional).

`regex` 1.13.2 dipakai untuk `pattern` pada schema custom tool (`loom-custom_tools`) dan `shlex` 2.0.1
untuk memecah command tool ke argv sebelum substitusi placeholder. Keduanya sudah di workspace dan
crate `loom-custom_tools`.

Catatan: dependensi yang dipakai di `Cargo.toml` tiap crate harus lewat `[workspace.dependencies]`.
Landlock diverifikasi dengan `cargo search`/`cargo info`: versi 0.4.8, lisensi MIT OR Apache-2.0,
MSRV 1.77; workspace MSRV 1.85. Dependensi hanya diaktifkan untuk target Linux.

Lintas platform (cek pemeliharaan dan versi terbaru dulu): `landlock` (sandbox Linux),
`home`/`dirs`, crate pembungkus aman untuk process group/Job Object (`unsafe` dilarang di workspace), `keyring`, `arboard`
(periksa feature Wayland), `crossterm` (periksa dukungan paste Windows di changelog terbaru). Resolusi executable/PATHEXT
memakai implementasi sendiri di `crates/platform/src/exec.rs` agar bisa diuji di Linux dengan `Os`/`PATH`/`PATHEXT` eksplisit.
