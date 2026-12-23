# Konvensi kode

## Umum
- Edition 2021, `rust-version` mengikuti root `Cargo.toml`, toolchain `stable`.
- Format: `cargo fmt` (lihat `rustfmt.toml`). Lint: `clippy -D warnings`. `unsafe` dilarang (lint workspace).
- Komentar dan dokumen dalam bahasa Indonesia; identifier dalam bahasa Inggris. Komentar menjelaskan
  *kenapa*, bukan *apa*.
- Satu stub = satu modul. Ganti isi stub `//! TODO: ...`; sisakan doc-comment `//!` yang menjelaskan modul.

## Error
- Batas antar-crate memakai `nonius_protocol::NoniusError`/`Result`. Di dalam crate boleh memakai tipe error
  sendiri (`thiserror`), lalu dikonversi di batas. Jangan `unwrap()/expect()` di kode non-tes
  kecuali invarian yang jelas (beri komentar).
- Pesan error untuk pengguna: ringkas, bisa ditindaklanjuti, tanpa membocorkan secret.

## Async & pembatalan
- `tokio`. Fungsi yang bisa lama menerima `&CancellationToken` dan memakai `tokio::select!`.
- Jangan memblokir runtime: pekerjaan blocking → `spawn_blocking`.
- Event ke frontend hanya lewat `EventSink`; jangan `println!` dari crate library.

## Tes
- Unit test di file yang sama (`#[cfg(test)]`); tes lintas-crate di `tests/integration/` dengan `provider::mock`.
- Tidak ada tes yang butuh jaringan atau API key. Tes waktu memakai durasi kecil, bukan `sleep` panjang.
- Setiap fitur baru: kasus normal, error, dan pembatalan.
- Tes file sistem memakai direktori sementara; hindari asumsi path Unix (CI menjalankan Windows).

## Lintas platform
- Ikuti `docs/PLATFORMS.md`. `cfg` OS hanya di `platform` atau di balik trait; selalu ada implementasi/fallback untuk ketiga OS.
- Logika yang berbeda per OS ditulis sebagai fungsi murni dengan `Os`/`PathStyle`/`ShellKind`/env/jam sebagai parameter,
  lalu diuji untuk ketiga gaya di Linux. Tes yang butuh OS asli diberi `#[cfg(unix)]`/`#[cfg(windows)]`.
- Jangan gabungkan path dengan string, jangan hardcode `/` atau `\`, jangan asumsikan shell atau huruf besar/kecil path.
- Jalankan `just platforms` sebelum selesai bila menyentuh kode OS-spesifik.

## Dependensi
- Ikuti `prompt.md` §9 (selalu terbaru, tanpa pin `=`, versi di `[workspace.dependencies]`).

## Git & commit
- Satu perubahan logis per commit; pesan commit bahasa Indonesia atau Inggris yang konsisten.
- Jangan commit `target/`, `.env`, atau data sesi.
