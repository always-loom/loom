# Rencana 3.3 — custom tools dari konfigurasi

Tanggal: 6 Desember 2026
Status: selesai di Linux (6 Des 2026); native CI 3 OS belum dijalankan.
Spesifikasi: `docs/superpowers/specs/2026-12-06-custom-tools-3-3-design.md`

## Ringkas

Implementasikan `nonius-custom_tools` dengan spec `[[tools]]` (name/description/command/input_schema),
validator subset JSON Schema, eksekusi argv terproteksi approval/sandbox/timeout/output, penghubung
ke `ToolRegistry` di core, `nonius tools list`, lalu tes dan dokumentasi.

## Langkah

- [x] Tulis spesifikasi dan rencana ini.
- [x] Tambah dependensi langsung `shlex` dan `regex` di workspace + `nonius-custom_tools`.
- [x] Implementasikan `custom_tools::spec`: parse command (`shlex`), validasi nama/description,
      placeholder vs schema, shape JSON Schema, gagal fast untuk keyword tak didukung.
- [x] Implementasikan `custom_tools::runner`: validasi argumen, substitusi literal, permission
      command, sandbox, process terborat, timeout/output/pembatalan, format output.
- [x] Ekstrak runner proses bersama dari `crates/tools/src/shell.rs` ke `process.rs`; pakai di
      shell dan custom tool; jalankan tes shell.
- [x] Tambah `CustomToolSettings`/`CustomToolConfig` di config, validasi dasar, sediakan
      `CoreBuilder::tool_registry` dan daftar custom tool di `ConfigSummary`.
- [x] Hubungkan ke `Core::build` (registrasi custom tool setelah skills).
- [x] Tambahkan CLI `nonius tools list` + tes parsing; perbarui `nonius config`.
- [x] Tes unit/integration: spec/schema/substitusi/eksekusi/permission/timeout/cancellation/
      sandbox, core registry, agent integration (Unix), CLI parse.
- [x] Perbarui `examples/nonius.toml`, `docs/CONFIGURATION.md`, `docs/EXTENSIONS.md`,
      `docs/FEATURES.md`, `docs/STATUS.md`, `docs/ROADMAP.md`, `docs/DESIGN_DECISIONS.md`,
      `docs/DEPENDENCIES.md` bila ada perubahan dependensi.
- [x] Jalankan `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
      `cargo test --workspace`, dan `just platforms`; laporkan OS/CI secara jujur.
- [ ] Selesaikan native CI ubuntu/macOS/Windows (tidak tersedia dalam sesi ini); STATUS menandai sebagai batas, bukan klaim lulus.

## Catatan implementasi

- `input_schema` adalah string JSON; semua placeholder harus properties + required.
- Format file memakai top-level `[[tools]]` (sesuai desain dan `examples/nonius.toml`), sedangkan
  field internal `Config` tetap `custom_tools` dan `RawConfig` memakai `#[serde(rename = "tools")]`.
- `nonius config` dan `nonius tools list` keduanya membaca registry/summary yang sama; config juga
  menampilkan daftar nama custom tool tanpa memulai model.
- Command langsung (tanpa shell); quote saat parse, substitusi setelah split.
- Exit non-zero tetap output; error hanya validasi/permission/process/sandbox/cancel.
- Schema unsupported gagal load, tidak diabaikan.
