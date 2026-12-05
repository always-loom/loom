# Status proyek

Terakhir diperbarui: 5 Des 2026. Perbarui file ini di akhir setiap sesi kerja.
Ringkasan otomatis per crate: `./scripts/status.sh`.

## Sudah diimplementasi (dengan tes)

| Area | Lokasi | Isi | Tes |
|---|---|---|---|
| Tipe bersama | `crates/protocol` | `Op`, `Event`, `Approval`, `TokenUsage`, `LoomError`, `Message`, `Attachment` | 3 |
| Runtime sesi | `crates/runtime` | `spawn_session`, antrean input, `Interrupt`, `ApprovalBroker`, `EventSink` | 7 |
| Katalog model | `crates/models` | `Catalog`, `ModelInfo`, `estimate_tokens`, `should_compact`, `cost_usd` | 4 |
| Retry provider | `crates/provider/src/retry.rs` | backoff, Retry-After, klasifikasi error, batal | 7 |
| Migrasi DB | `crates/session/src/migrations.rs` | skema v1 (sesi/pesan/usage), v2 (FTS5), tolak DB lebih baru | 5 |
| Fondasi lintas OS | `crates/platform` | tipe OS/path/shell, direktori dari env, pemilihan dan quoting shell, deteksi terminal, parsing path drag-drop, antarmuka kill pohon proses | 17 |
| Wiring | root `Cargo.toml`, tiap `Cargo.toml` | workspace deps, lint, dependensi antar-lapisan | — |
| Infrastruktur | `.github/workflows/ci.yml`, `justfile`, `rustfmt.toml`, `.gitattributes`, `scripts/` | CI 3 OS (`fail-fast: false`) + job cross-check, `just check`, `just platforms` | — |
| Dokumentasi lintas OS | `docs/PLATFORMS.md`, `docs/KEYBINDINGS.md` | desain dan panduan uji lintas OS | — |

Total: **43 tes lulus**. Diverifikasi di Linux dengan Rust 1.100.1 dan dependensi terbaru per 5 Des 2026
(`just check` bersih). `just platforms` juga lulus untuk Windows GNU dan dua target macOS dari Linux.
Perilaku native macOS/Windows dan CI tiga OS belum diverifikasi; tugas roadmap 1.0 menunggu CI.

## Masih stub (satu baris `//! TODO`)

Semua modul lain. Contoh penting berikutnya: `provider/{anthropic,openai,gemini,ollama,registry,mock,capabilities}`,
`config/*`, `tools/*`, `sandbox/*`, `permission/*`, `prompt/*`, `session/{store,history,cost,resume,export}`,
`agent/*`, seluruh `frontends/*`, serta crate ekstensibilitas (`mcp`, `skills`, `plugin`, `installer`, ...).

## Celah yang sudah diketahui

- `Message` masih minimal (`role` + `text`); perlu blok konten (teks, gambar, tool_use, tool_result) saat provider dibuat.
- Belum ada tipe permintaan/stream untuk provider (`ChatRequest`, `StreamEvent`).
- `LoomError` belum punya varian `Io`/`Parse`; tambahkan bila diperlukan.
- `estimate_tokens` hanya heuristik; ganti/pelengkap dengan hitungan token dari provider bila tersedia.
- Retry belum memakai jitter (sengaja, deterministik); pertimbangkan bila ada banyak klien paralel.
- `parse_retry_after` hanya format detik (bukan tanggal HTTP).
- Crate `core` masih kosong; `frontends/gateway` belum punya modul.
- Format manifest plugin/marketplace masih draf (`docs/EXTENSIONS.md`); cocokkan dengan spesifikasi
  Claude terbaru sebelum implementasi.
- Tes dijalankan hanya di Linux. Kompilasi ke `x86_64-pc-windows-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin` (crate tanpa
  dependensi C) diverifikasi dari Linux dengan `scripts/check_platforms.sh` (5 Des 2026, Rust 1.100.1). **Perilaku native di
  macOS/Windows belum diuji**; CI tiga OS belum dijalankan (workspace tidak tersedia sebagai repositori Git di lingkungan ini).
- Copy/paste TUI sudah didesain (`docs/KEYBINDINGS.md`) tetapi belum ada kodenya. Angka burst (10 ms / 3 karakter) hanya titik awal
  dan harus diukur di Windows asli. Perilaku `Ctrl+V` di Windows Terminal/konsol legacy dan paste di tmux **belum diverifikasi**.
- Sandbox Windows hanya berupa rencana tahap awal (path policy + approval); belum ada isolasi tingkat OS.
- `scripts/check_platforms.sh` mengecualikan crate dengan dependensi C (rusqlite) dan dependennya; perbarui daftar `EXCLUDE` saat menambah crate serupa.
