# Status proyek

Terakhir diperbarui: 5 Des 2026. Perbarui file ini di akhir setiap sesi kerja.
Ringkasan otomatis per crate: `./scripts/status.sh`.

## Sudah diimplementasi (dengan tes)

| Area | Lokasi | Isi | Tes |
|---|---|---|---|
| Tipe bersama | `crates/protocol` | `Op`, `Event`, `Approval`, `TokenUsage`, `LoomError`, `Message` berbasis content blocks, `ChatRequest`, `StreamEvent` | 4 |
| Runtime sesi | `crates/runtime` | `spawn_session`, antrean input, `Interrupt`, `ApprovalBroker`, `EventSink` | 7 |
| Katalog model | `crates/models` | `Catalog`, `ModelInfo`, `Catalog::from_config`, `estimate_tokens`, `should_compact`, `cost_usd` | 5 |
| Provider LLM | `crates/provider` | trait streaming, mock, capabilities, registry, Anthropic Messages, OpenAI-compatible, parser SSE, HTTP error mapping, retry | 26 |
| Retry provider | `crates/provider/src/retry.rs` | backoff, Retry-After, klasifikasi error, batal; termasuk dalam total tes provider | — |
| Session store | `crates/session` | migrasi v1-v3, SQLite CRUD, pesan terstruktur, history/FTS5, usage/cost, resume, ekspor JSON, penggantian riwayat atomik untuk compaction | 18 |
| Fondasi lintas OS | `crates/platform` | tipe OS/path/shell, direktori dari env, pemilihan dan quoting shell, deteksi terminal, parsing path drag-drop, antarmuka kill pohon proses | 17 |
| Konfigurasi | `crates/config` | lapisan TOML global/proyek, `.env`, environment proses, profil, provider/API key, validasi, paths, migrasi versi | 10 |
| Permission | `crates/permission` | policy evaluator, approval sekali/sesi/tolak, prompt, diff terbatas | 10 |
| Sandbox | `crates/sandbox` | Landlock Linux fail-closed (ABI v10), profil Seatbelt, fallback path-only Windows, execpolicy | 13 |
| Tools | `crates/tools` | registry, read/write/edit, grep/glob, shell, apply_patch; path workspace, approval, sandbox shell per OS, output terbatas, pembatalan, timeout, proses anak | 28 |
| Prompt | `crates/prompt` | system prompt, instruksi proyek, skema tool, gaya jawaban, estimasi dan rencana compaction | 10 |
| Agent loop | `crates/agent` | `TurnRunner` provider→tool→hasil, event, pembatalan, usage, build/plan, approval plan/tool, compaction persisten; request provider wajib melewati outbound guard | 12 |
| Core | `crates/core` | pemuatan config, konstruksi provider, registry tools, session runtime, SQLite, diagnostics, dan guard secret outbound | 5 |
| Security scanner | `crates/security/src/secrets.rs` | pola umum private key/token/credential; blokir input sensitif sebelum disimpan dan blokir request outbound | 2 |
| CLI | `frontends/cli` | REPL, `exec`, `auth`, `config`, `doctor`, format JSON dan stream JSON | 4 |
| Wiring | root `Cargo.toml`, tiap `Cargo.toml` | workspace deps, lint, dependensi antar-lapisan | — |
| Infrastruktur | `.github/workflows/ci.yml`, `justfile`, `rustfmt.toml`, `.gitattributes`, `scripts/` | CI native 3 OS + cross-check; crate provider dikecualikan dari cross-check karena backend TLS berbasis C | — |
| Dokumentasi lintas OS | `docs/PLATFORMS.md`, `docs/KEYBINDINGS.md` | desain dan panduan uji lintas OS | — |

Total: **171 tes lulus** setelah implementasi lokal 1.8. Diverifikasi di Linux dengan Rust 1.100.1
(`just check` mencakup fmt, clippy, dan seluruh tes workspace). Implementasi permission dan sandbox 1.4 lulus tes lokal;
roadmap 1.3 dan 1.4 tetap menunggu CI native tiga OS.
`just platforms` memeriksa Windows GNU dan dua target macOS dari Linux; provider, session, dan dependennya
(termasuk agent) dikecualikan karena backend TLS serta SQLite bundled memerlukan compiler C target.
Roadmap 1.0 dianggap selesai sesuai
keputusan pemilik, sedangkan roadmap 1.2 selesai berdasarkan tes dan cross-check; CI native tiga OS tidak
dijalankan dalam sesi ini dan perilaku native macOS/Windows belum diverifikasi. Roadmap 1.8 sudah diuji lokal,
termasuk menulis file sungguhan dengan provider mock dan approval runtime, tetapi menunggu CI native tiga OS.

## Masih stub (satu baris `//! TODO`)

`agent/{parallel,subagent}` (roadmap 4.2), `security/{audit_log,budget}` (roadmap 4.5), serta modul lain yang belum dikerjakan. Contoh penting berikutnya:
`provider/{gemini,ollama,cache,fallback,router}`,
`config/keybinds.rs`,
seluruh `frontends/*`, serta crate ekstensibilitas (`mcp`, `skills`, `plugin`, `installer`, ...).

## Celah yang sudah diketahui

- Core kini merakit adapter Anthropic/OpenAI-compatible dari konfigurasi; model/provider yang tidak tersedia menghasilkan error sebelum sesi dimulai.
- `loom auth` hanya memeriksa API key via `api_key_env`; keyring/OAuth masih roadmap 4.6.
- Retry mencakup request sampai respons HTTP berhasil diterima; error yang terjadi setelah SSE mulai dikirim diteruskan ke stream dan tidak memulai ulang respons parsial.
- `LoomError` belum punya varian `Io`/`Parse`; tambahkan bila diperlukan.
- `estimate_tokens` hanya heuristik; ganti/pelengkap dengan hitungan token dari provider bila tersedia.
- Retry belum memakai jitter (sengaja, deterministik); pertimbangkan bila ada banyak klien paralel.
- `parse_retry_after` hanya format detik (bukan tanggal HTTP).
- `frontends/gateway` belum punya modul.
- Format manifest plugin/marketplace masih draf (`docs/EXTENSIONS.md`); cocokkan dengan spesifikasi
  Claude terbaru sebelum implementasi.
- Tes dijalankan hanya di Linux. Kompilasi ke `x86_64-pc-windows-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin` (crate tanpa
  dependensi C) diverifikasi dari Linux dengan `scripts/check_platforms.sh` (5 Des 2026, Rust 1.100.1). **Perilaku native di
  macOS/Windows belum diuji**; run CI GitHub sebelumnya tidak dimulai karena akun pemilik terkunci akibat billing.
- Copy/paste TUI sudah didesain (`docs/KEYBINDINGS.md`) tetapi belum ada kodenya. Angka burst (10 ms / 3 karakter) hanya titik awal
  dan harus diukur di Windows asli. Perilaku `Ctrl+V` di Windows Terminal/konsol legacy dan paste di tmux **belum diverifikasi**.
- Sandbox Windows hanya berupa rencana tahap awal (path policy + approval); belum ada isolasi tingkat OS.
- Scanner security baru memblokir pola umum private key/token/credential, bukan deteksi menyeluruh; gambar tidak dipindai,
  dan tool output yang terdeteksi dapat tetap tersimpan lokal meski request provider diblokir. Audit log dan batas biaya masih 4.5.
- `loom doctor` melaporkan sandbox platform yang dipilih, tetapi kernel/launcher sandbox baru benar-benar diuji saat tool shell berjalan.
- Compaction sudah memanggil provider melalui outbound guard, mempertahankan pasangan tool call/result, dan
  mengganti riwayat secara atomik; estimasi token tetap heuristik.
- macOS Seatbelt dibuat lewat `sandbox-exec` yang deprecated; profil sudah diuji sebagai teks di Linux, belum diuji
  pada host macOS. Windows hanya memakai path policy dan approval shell; belum ada isolasi OS.
- `scripts/check_platforms.sh` mengecualikan crate dengan dependensi C (rusqlite) dan dependennya; perbarui daftar `EXCLUDE` saat menambah crate serupa.
