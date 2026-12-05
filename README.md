# loom

Agent AI berbasis CLI/TUI yang ditulis dengan Rust (terinspirasi Codex CLI, Gemini CLI, OpenCode, Hermes Agent, OpenClaw).

**Status**: agent loop, core, dan CLI dasar tersedia. CI native macOS/Windows belum diverifikasi;
lihat [status](docs/STATUS.md) dan [roadmap](docs/ROADMAP.md).

## Mulai

Konfigurasikan provider dan model terlebih dahulu sesuai [panduan konfigurasi](docs/CONFIGURATION.md).
API key tetap berada di environment atau `.env`; Loom tidak menyimpannya di TOML.

```
cargo run -p loom-cli -- --help
cargo run -p loom-cli -- config
cargo run -p loom-cli -- auth
cargo run -p loom-cli -- doctor
cargo run -p loom-cli -- exec "Perbaiki bug pada file ini" --output-format stream-json
cargo run -p loom-cli         # REPL sederhana; /exit untuk keluar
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
