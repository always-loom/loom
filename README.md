# loom

Agent AI berbasis CLI/TUI yang ditulis dengan Rust (terinspirasi Codex CLI, Gemini CLI, OpenCode, Hermes Agent, OpenClaw).

**Status**: fondasi dan adapter provider (Anthropic Messages, OpenAI-compatible) tersedia; konfigurasi, agent loop,
dan CLI masih dalam pengembangan. CI native macOS/Windows belum diverifikasi.
Lihat `docs/STATUS.md` dan `docs/ROADMAP.md`.

## Mulai
```
cargo test --workspace      # baseline lokal saat ini: 63 tes
just check                  # fmt + clippy + test
just status                 # crate terisi vs stub
just deps                   # cek versi dependensi terbaru
```

`cargo run -p loom-cli` saat ini hanya membangun binary placeholder; CLI agent belum selesai.

## Melanjutkan pengembangan dengan AI

1. Pasang Rust stable terbaru (`rustup update stable`), lalu jalankan `cargo test --workspace` (baseline: 26 tes lulus).
2. Buka folder ini di agent AI pilihanmu (opencode, Codex CLI, Gemini CLI, Claude Code, dll).
   `AGENTS.md` dan `CLAUDE.md` sudah mengarahkan agent ke `prompt.md`.
3. Pesan pembuka yang disarankan:

   > Baca `prompt.md` sampai habis, lalu ikuti alur kerjanya. Kerjakan tugas pertama yang belum
   > dicentang di `docs/ROADMAP.md`. Gunakan versi dependensi terbaru dan akhiri dengan laporan singkat.

4. Satu tugas ROADMAP per sesi; di akhir sesi pastikan `docs/STATUS.md` dan `docs/ROADMAP.md` diperbarui.

Perintah berguna: `just check` (fmt + clippy + tes), `just status`, `just deps`, `just update`.
