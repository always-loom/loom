# loom

Agent AI berbasis CLI/TUI yang ditulis dengan Rust (terinspirasi Codex CLI, Gemini CLI, OpenCode, Hermes Agent, OpenClaw).

**Status**: agent loop, core, dan CLI dasar tersedia. CI installer native macOS/Windows belum diverifikasi;
lihat [status](docs/STATUS.md) dan [roadmap](docs/ROADMAP.md).

## Instalasi

Linux, macOS, WSL, Git Bash, MSYS2, atau Cygwin:

```sh
curl -fsSL https://useloom.my.id/install.sh | sh
```

Windows native melalui PowerShell:

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://useloom.my.id/install.ps1 | iex"
```

Installer memakai binary rilis GitHub, memverifikasi SHA-256, dan menawarkan
`loom setup` di terminal interaktif. WSL memasang binary Linux. Git Bash, MSYS2,
dan Cygwin memasang `loom.exe`. Lihat [status rilis](docs/STATUS.md) untuk
kesiapan endpoint dan [panduan instalasi](docs/INSTALL.md) untuk opsi, checksum,
update, dan uninstall.

## Mulai dari checkout lokal

Untuk membangun dan memasang binary dari source dengan Cargo:

```sh
cargo install --path frontends/cli --locked
```

Pastikan direktori bin Cargo tersedia di `PATH` (`~/.cargo/bin` secara default), lalu
jalankan `loom setup`. Lihat [panduan konfigurasi](docs/CONFIGURATION.md) untuk opsi lainnya.

```
loom                          # buka TUI
loom --help
loom config
loom auth
loom doctor
loom exec "Perbaiki bug pada file ini" --output-format stream-json
```

`--output-format json` menghasilkan satu objek hasil; `stream-json` menghasilkan satu event JSON per baris.
Persetujuan tool meminta input interaktif; jika stdin bukan terminal, operasi yang memerlukan approval ditolak.
`loom auth` hanya memeriksa environment provider; penyimpanan keyring/OAuth masih ada di roadmap.

## Pengembangan

```
cargo test --workspace
just check
just status
just deps
```

## Melanjutkan pengembangan dengan AI

1. Pasang Rust stable terbaru (`rustup update stable`), lalu jalankan `cargo test --workspace`.
2. Buka folder ini di agent AI pilihanmu (opencode, Codex CLI, Gemini CLI, Claude Code, dll).
   `AGENTS.md` dan `CLAUDE.md` sudah mengarahkan agent ke `prompt.md`.
3. Pesan pembuka yang disarankan:

   > Baca `prompt.md` sampai habis, lalu ikuti alur kerjanya. Kerjakan tugas pertama yang belum
   > dicentang di `docs/ROADMAP.md`. Gunakan versi dependensi terbaru dan akhiri dengan laporan singkat.

4. Satu tugas ROADMAP per sesi; di akhir sesi pastikan `docs/STATUS.md` dan `docs/ROADMAP.md` diperbarui.

Perintah berguna: `just check` (fmt + clippy + tes), `just status`, `just deps`, `just update`.

## Lisensi

Kode Loom dan skrip instalasinya berlisensi [Apache License 2.0](LICENSE).
Dependensi pihak ketiga mengikuti lisensinya masing-masing.
