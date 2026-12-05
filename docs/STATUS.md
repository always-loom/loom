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
| Session store | `crates/session` | migrasi v1-v3, SQLite CRUD, pesan terstruktur, history/FTS5, usage/cost, resume, ekspor JSON | 16 |
| Fondasi lintas OS | `crates/platform` | tipe OS/path/shell, direktori dari env, pemilihan dan quoting shell, deteksi terminal, parsing path drag-drop, antarmuka kill pohon proses | 17 |
| Konfigurasi | `crates/config` | lapisan TOML global/proyek, `.env`, environment proses, profil, provider/API key, validasi, paths, migrasi versi | 10 |
| Permission | `crates/permission` | policy evaluator, approval sekali/sesi/tolak, prompt, diff terbatas | 10 |
| Sandbox | `crates/sandbox` | Landlock Linux fail-closed (ABI v10), profil Seatbelt, fallback path-only Windows, execpolicy | 13 |
| Tools | `crates/tools` | registry, read/write/edit, grep/glob, shell, apply_patch; path workspace, approval, sandbox shell per OS, output terbatas, pembatalan, timeout, proses anak | 28 |
| Prompt | `crates/prompt` | system prompt, instruksi proyek, skema tool, gaya jawaban, estimasi dan rencana compaction | 10 |
| Wiring | root `Cargo.toml`, tiap `Cargo.toml` | workspace deps, lint, dependensi antar-lapisan | — |
| Infrastruktur | `.github/workflows/ci.yml`, `justfile`, `rustfmt.toml`, `.gitattributes`, `scripts/` | CI native 3 OS + cross-check; crate provider dikecualikan dari cross-check karena backend TLS berbasis C | — |
| Dokumentasi lintas OS | `docs/PLATFORMS.md`, `docs/KEYBINDINGS.md` | desain dan panduan uji lintas OS | — |

Total: **146 tes lulus**. Diverifikasi di Linux dengan Rust 1.100.1 dan dependensi terbaru per 5 Des 2026
(`just check` lulus setelah implementasi 1.6). Implementasi permission dan sandbox 1.4 lulus tes lokal;
roadmap 1.3 dan 1.4 tetap menunggu CI native tiga OS.
`just platforms` memeriksa Windows GNU dan dua target macOS dari Linux; provider tidak
termasuk karena backend TLS `aws-lc-sys` memerlukan compiler C target. Roadmap 1.0 dianggap selesai sesuai
keputusan pemilik, sedangkan roadmap 1.2 selesai berdasarkan tes dan cross-check; CI native tiga OS tidak
dijalankan dalam sesi ini dan perilaku native macOS/Windows belum diverifikasi.

## Masih stub (satu baris `//! TODO`)

Semua modul lain. Contoh penting berikutnya: `provider/{gemini,ollama,cache,fallback,router}`,
`config/keybinds.rs`,
`agent/*`, seluruh `frontends/*`, serta crate ekstensibilitas (`mcp`, `skills`, `plugin`, `installer`, ...).

## Celah yang sudah diketahui

- Konfigurasi dan pemuatan API key via `api_key_env` tersedia; adapter provider belum dirakit otomatis dari config dan masih menerima endpoint/key saat dikonstruksi.
- Retry mencakup request sampai respons HTTP berhasil diterima; error yang terjadi setelah SSE mulai dikirim diteruskan ke stream dan tidak memulai ulang respons parsial.
- `LoomError` belum punya varian `Io`/`Parse`; tambahkan bila diperlukan.
- `estimate_tokens` hanya heuristik; ganti/pelengkap dengan hitungan token dari provider bila tersedia.
- Retry belum memakai jitter (sengaja, deterministik); pertimbangkan bila ada banyak klien paralel.
- `parse_retry_after` hanya format detik (bukan tanggal HTTP).
- Crate `core` masih kosong; `frontends/gateway` belum punya modul.
- Format manifest plugin/marketplace masih draf (`docs/EXTENSIONS.md`); cocokkan dengan spesifikasi
  Claude terbaru sebelum implementasi.
- Tes dijalankan hanya di Linux. Kompilasi ke `x86_64-pc-windows-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin` (crate tanpa
  dependensi C) diverifikasi dari Linux dengan `scripts/check_platforms.sh` (5 Des 2026, Rust 1.100.1). **Perilaku native di
  macOS/Windows belum diuji**; run CI GitHub sebelumnya tidak dimulai karena akun pemilik terkunci akibat billing.
- Copy/paste TUI sudah didesain (`docs/KEYBINDINGS.md`) tetapi belum ada kodenya. Angka burst (10 ms / 3 karakter) hanya titik awal
  dan harus diukur di Windows asli. Perilaku `Ctrl+V` di Windows Terminal/konsol legacy dan paste di tmux **belum diverifikasi**.
- Sandbox Windows hanya berupa rencana tahap awal (path policy + approval); belum ada isolasi tingkat OS.
- Approval policy sudah menyediakan `resolve` sekali/sesi, tetapi integrasi pemintaannya dengan `ApprovalBroker`
  menunggu agent loop roadmap 1.7. CLI `/doctor` juga belum tersedia sampai integrasi core/CLI roadmap 1.8.
- Compaction sudah menghitung ambang dan menyiapkan pesan riwayat untuk diringkas, tetapi pemanggilan model dan
  penggantian riwayat akan diintegrasikan oleh agent loop roadmap 1.7.
- macOS Seatbelt dibuat lewat `sandbox-exec` yang deprecated; profil sudah diuji sebagai teks di Linux, belum diuji
  pada host macOS. Windows hanya memakai path policy dan approval shell; belum ada isolasi OS.
- `scripts/check_platforms.sh` mengecualikan crate dengan dependensi C (rusqlite) dan dependennya; perbarui daftar `EXCLUDE` saat menambah crate serupa.
