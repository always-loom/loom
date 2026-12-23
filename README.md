# Nonius

Nonius adalah agen AI open source berbasis Rust untuk terminal (`v0.7.0`). Gunakan TUI interaktif atau CLI untuk meminta bantuan model, menjalankan tool di workspace, dan mengelola sesi.

**Status:** beta, aktif dikembangkan. API dan perilaku dapat berubah. Baca [status proyek](docs/STATUS.md), [roadmap](docs/ROADMAP.md), dan [batasan yang diketahui](docs/PLATFORMS.md) sebelum mengandalkan fitur tertentu.

[![Lisensi Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

## Fitur

- Provider OpenAI-compatible, Anthropic, Gemini, Ollama, dan endpoint kustom; pilihan model, fallback, serta pencatatan token.
- TUI interaktif dan `nonius exec`, sesi tersimpan, pencarian sesi, memory, skills, subagent, dan prompt yang membaca konteks proyek.
- Tool workspace untuk membaca, menulis, mengedit, dan menerapkan patch; tool shell berjalan melalui approval dan sandbox platform.
- Tool web `web_fetch`; `web_search` tersedia dengan API key. Browser dan media dapat ditambahkan melalui MCP.
- MCP, gateway Telegram/Discord, dan pengelolaan job cron selama proses Nonius aktif.
- Trust workspace interaktif via modal TUI (`trust_dialog.rs`) dengan live reload konfigurasi (`Core::trust_and_reload_workspace`), plus perintah CLI `nonius trust [--status]` dan `nonius untrust`.
- Verifikasi plugin (`nonius plugin verify`), diagnostik platform (`nonius doctor`), dan redaksi rahasia otomatis pada `audit.jsonl` serta ekspor sesi.
- Installer POSIX dan PowerShell dengan verifikasi SHA-256 serta paket rilis untuk enam target CPU/OS.

Tool khusus memerlukan konfigurasi tambahan. Browser membutuhkan server Playwright MCP; media membutuhkan server/provider MCP. Computer use desktop, Kanban persisten, komentar inline pada artifact, nodes/perangkat, dan cron daemon di luar proses Nonius belum tersedia. Rincian ada di [status](docs/STATUS.md).

## Fitur TUI

Modul yang aktif di TUI (`frontends/tui/src/app.rs`):
- Header dinamis (versi `CARGO_PKG_VERSION`, nama workspace, branch git, badge mode dan trust) serta welcome banner di tengah layar.
- Toggle runtime `/mode` (`build` / `plan` / `plan-only`) yang tersinkron dengan `CoreSession::set_mode`.
- Render Markdown berwarna: heading, inline code, blok kode berbingkai, tabel, blockquote, dan badge status.
- Tautan yang dapat diklik untuk URL (`http`/`https` saja), path file, dan perintah, serta tampilan output baru untuk `/help`, `/tools`, dan `/doctor`.
- Command palette (`Ctrl+K` / `Ctrl+P`).
- Pencarian dalam percakapan (`Ctrl+F`, `Enter`/`Shift+Enter`, `Esc`).
- Riwayat input dan auto-save draft (`DraftStore`).
- Preset tema `/theme [name]` (`dark`, `light`, `catppuccin`, `gruvbox`, `tokyo-night`) dan konfigurasi `~/.nonius/theme.toml`.
- Modal `/sessions` (resume, rename, delete dengan konfirmasi, fork), `/worktrees`, wizard onboarding `/init`, dan kartu diagnostik post-edit (`diagnostics.rs`).
- Peringatan konteks >80% dengan `/compact`, perintah git `/diff` dan `/status`, serta `/export [md|json]` dengan redaksi rahasia.
- Auto-checkpoint sebelum edit multi-file/perintah shell berisiko (`Core::maybe_auto_checkpoint`), autocomplete perintah kustom (`.nonius/commands/`, `~/.nonius/commands/`).
- Countdown retry streaming, dukungan `NO_COLOR` / mode ASCII (`TERM=dumb`, `NONIUS_ASCII=1`), scrollbar + indikator `↓ New messages`, serta viewport clipping untuk scrollback panjang (2.000+ baris).
- Inline diff viewer (`diff_view.rs`), kartu tool collapsible (`tool_card.rs`), panel subagent (`subagent_panel.rs`), dan fuzzy `@file` picker dengan side preview (`file_picker.rs`).
- Picker seragam (`choice_picker.rs` untuk `/mode`, `/theme`, `/export`) serta divider `─` dan highlight baris terpilih yang aman untuk `NO_COLOR` di semua picker native (`/model`, `/permissions`, `/attachments`, `/cd`/`/dir`/`/workspace`, `/fork`, `/resume`/`/sessions`, `/provider`, `/worktrees`, `/init`).
- Spacing antar giliran (`You`/`Nonius`/`Info`), baris `Info` redup & collapsible, dan gating approval mode `[Plan]` agar obrolan Q&A biasa tidak memicu modal persetujuan.
- Guard root luas (`/`, `/home`, ancestor `$HOME`) dengan file watcher non-blocking dan batas `WalkBuilder` (`crates/workspace/src/ignore.rs`).
- Hardening `v0.7.0`: cache/ranking repo map (`repo_map_cache.rs`), ketahanan LSP (`lsp_resilience.rs`), kesehatan/guard MCP (`mcp_health.rs`), fallback router + tracking cache (`routing_stats.rs`, indikator `↪ {model}`), skema `nonius exec --json` & guard debounce Watch Mode (`exec_watch.rs`), manajemen konflik `/skills` (`skills_view.rs`), serta preset `~/.nonius/keybindings.toml` (`default`/`vim`).

## Keybindings dan Slash Commands

### Keybindings Utama TUI

| Tombol | Fungsi |
|---|---|
| `Ctrl+K` / `Ctrl+P` | Buka command palette |
| `Ctrl+F` | Cari teks dalam percakapan |
| `Enter` / `Shift+Enter` | Pindah hasil pencarian berikutnya / sebelumnya |
| `Esc` | Tutup palette, pencarian, atau dialog aktif |

### Slash Commands

| Perintah | Fungsi |
|---|---|
| `/help` | Tampilkan daftar perintah dan ringkasan bantuan |
| `/tools` | Tampilkan daftar tool yang tersedia |
| `/doctor` | Jalankan diagnostik runtime dan platform |
| `/mode [build\|plan\|plan-only]` | Ubah mode kerja sesi secara runtime |
| `/theme [name]` | Ganti tema (`dark`, `light`, `catppuccin`, `gruvbox`, `tokyo-night`) |

Referensi lengkap tersedia di [panduan keybindings](docs/KEYBINDINGS.md).

## Instalasi

### Linux, macOS, WSL, Git Bash, MSYS2, dan Cygwin

```sh
curl -fsSL https://usenonius.my.id/install.sh | sh
```

WSL memasang binary Linux. Git Bash, MSYS2, dan Cygwin memasang `nonius.exe`.

### Windows native

Jalankan di PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -Command "irm https://usenonius.my.id/install.ps1 | iex"
```

Installer mengambil arsip dari GitHub Releases dan memeriksa SHA-256 sebelum pemasangan. Lihat [panduan instalasi](docs/INSTALL.md) untuk opsi, verifikasi manual, pembaruan, dan penghapusan.

Rilis menyediakan target berikut:

| OS | x86_64 | aarch64 |
|---|---|---|
| Linux | `x86_64-unknown-linux-musl` | `aarch64-unknown-linux-musl` |
| macOS | `x86_64-apple-darwin` | `aarch64-apple-darwin` |
| Windows | `x86_64-pc-windows-msvc` | `aarch64-pc-windows-msvc` |

CI membangun dan menjalankan smoke test installer pada runner native. Uji manual pada mesin macOS dan Windows masih tercatat di [daftar verifikasi rilis](docs/INSTALL.md#daftar-uji-manual-sebelum-rilis). Rilis beta belum ditandatangani dengan Developer ID, Authenticode, atau notarization.

### Build dari source

Pasang Rust stable (MSRV 1.90), lalu:

```sh
cargo install --locked --path frontends/cli
```

## Konfigurasi dan penggunaan

Jalankan wizard untuk memilih provider dan model:

```sh
nonius setup
nonius doctor
```

Atau kelola trust workspace, verifikasi plugin, dan mulai Nonius:

```sh
nonius trust [--status]
nonius untrust
nonius plugin verify
nonius
nonius exec "Ringkas file README.md" --output-format stream-json
nonius --help
```

`nonius exec --stdin --output-format stream-json` menerima tugas dari stdin. Hasil terstruktur memakai satu event JSON per baris. Detail provider, kredensial, sandbox, MCP, serta environment variable ada di [panduan konfigurasi](docs/CONFIGURATION.md).

Web search membutuhkan API key pencarian. Web fetch hanya mengambil halaman publik yang diizinkan, meminta approval jaringan, dan tidak merender JavaScript. Untuk halaman dinamis, pasang browser MCP. Periksa server MCP dan sumbernya sebelum menyetujui pemakaiannya.

## Keamanan

Nonius meminta approval untuk tool yang mengubah workspace, menjalankan shell, atau mengakses jaringan. Sandbox bergantung pada OS: Landlock di Linux, Seatbelt di macOS, dan AppContainer di Windows. `nonius doctor` melaporkan kemampuan platform. Mode sandbox `full` menjalankan tool tanpa pembatasan sandbox OS; gunakan hanya untuk lingkungan yang Anda percayai.

Konten dari model, web, dan MCP adalah data tidak tepercaya. Rahasia disamarkan secara otomatis pada `audit.jsonl` dan ekspor sesi. Jangan berikan kredensial yang tidak diperlukan. Baca [konfigurasi keamanan](docs/CONFIGURATION.md) dan [dukungan platform](docs/PLATFORMS.md).

## Pengembangan

Clone repository, pasang Rust stable dan `just`, lalu jalankan:

```sh
just check       # format, Clippy -D warnings, dan tes workspace
just platforms   # cek kompilasi enam target dari Linux
just status      # ringkasan crate
just deps        # audit dependensi workspace
```

Tes jaringan langsung memerlukan endpoint dan kredensial, sehingga tidak berjalan dalam suite bawaan. Cross-check dari Linux memverifikasi kompilasi, bukan perilaku runtime native. CI native Linux, macOS, dan Windows menjalankan build/test; lihat [arsitektur](docs/ARCHITECTURE.md), [konvensi](docs/CONVENTIONS.md), dan [panduan platform](docs/PLATFORMS.md).

## Kontribusi

Issue dan pull request dipersilakan. Untuk perubahan besar, buka issue lebih dulu agar arah desain selaras. Sertakan tes untuk perilaku baru, jalankan `just check`, dan perbarui `docs/STATUS.md` serta `docs/ROADMAP.md` bila perubahan memengaruhi status atau rencana. Ikuti batas lapisan di [arsitektur](docs/ARCHITECTURE.md) dan konvensi di [docs/CONVENTIONS.md](docs/CONVENTIONS.md).

## Lisensi

Nonius dan skrip instalasinya berlisensi [Apache License 2.0](LICENSE). Dependensi pihak ketiga mengikuti lisensinya masing-masing; lihat [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).

## Tautan

- [Releases dan unduhan](https://github.com/koff1ee/nonius/releases)
- [Panduan instalasi](docs/INSTALL.md)
- [Konfigurasi](docs/CONFIGURATION.md)
- [Status](docs/STATUS.md) · [Roadmap](docs/ROADMAP.md)
