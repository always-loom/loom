# Catatan keputusan desain

Tambahkan entri baru di bawah (tanggal, keputusan, alasan, alternatif yang ditolak).

1. **Kontrak Op/Event di `runtime`** (Codex-style). Semua frontend (TUI, exec, server, ACP) memakai satu
   jalur: `submit(Op)` / `subscribe() -> Event`. Alternatif ditolak: tiap frontend memanggil core dengan caranya sendiri.
2. **Satu turn pada satu waktu + antrean**. Input saat turn berjalan diantre; `Interrupt` mengosongkan antrean.
3. **Pembatalan lewat `CancellationToken` yang diteruskan ke semua operasi panjang.** Approval yang menggantung
   saat batal = `Deny`.
4. **`TurnRunner` didefinisikan di `runtime`, diimplementasi di `agent`** supaya `runtime` tidak bergantung ke `agent`.
5. **Harga model tidak di-hardcode.** Diisi dari config; tanpa harga → biaya `None`. Alasan: harga berubah dan
   angka usang menyesatkan.
6. **Estimasi token = heuristik** (±4 karakter ASCII/token, non-ASCII 1/token). Hanya untuk keputusan compaction.
7. **Retry tanpa jitter** agar deterministik dan tanpa dependensi acak; Retry-After server dihormati dan dibatasi.
8. **Perbandingan ambang compaction memakai bilangan bulat (per mil)** — sempat salah karena galat pembulatan float.
9. **Migrasi SQLite via `PRAGMA user_version`**, tiap migrasi satu transaksi; database dari versi lebih baru ditolak.
10. **Plugin = bundel manifest + subprocess**, bukan `dylib` (tidak ada ABI Rust yang stabil).
11. **MCP via subprocess stdio** (termasuk `npx -y paket`); Rust tidak perlu menjalankan npx sendiri selain spawn proses.
12. **Lint `unused_dependencies` dimatikan di workspace** karena stub sengaja sudah memasang dependensi lapisan.
13. **Versi dependensi longgar + `Cargo.lock` di-commit.** Pin `=` hanya sempat dipakai saat lingkungan awal
    memakai Rust 1.75; sudah dihapus setelah diverifikasi dengan Rust 1.100.1.
14. **Satu direktori data `~/.loom` di semua OS** (override `LOOM_HOME`; Windows `%USERPROFILE%\.loom`). Alasan: sederhana
    dan konsisten di dokumentasi. Alternatif ditolak: XDG / `~/Library/Application Support` / `%APPDATA%` (lebih sesuai
    konvensi OS tetapi menambah cabang kode dan kebingungan dokumentasi). Bisa diubah bila pemilik menginginkannya.
15. **Crate `platform` untuk kode spesifik OS yang bisa diuji di Linux**: fungsi murni dengan `Os`/`PathStyle`/`ShellKind`/env/jam
    sebagai parameter. Alasan: pemilik hanya punya Linux; logika Windows/macOS harus tetap bisa dites.
16. **Paste lewat tiga jalur** (bracketed paste, paste-burst, `Ctrl+V` baca clipboard). Alasan: crossterm tidak mengirim
    `Event::Paste` di Windows, terminal sering mengambil tombol paste sendiri, dan paste terminal hanya membawa teks.
    Periksa ulang changelog crossterm; bila Windows sudah didukung, jalur burst tetap dipertahankan sebagai fallback.
17. **Seleksi mouse digambar TUI sendiri; OSC 52 hanya untuk terminal di allowlist.** Alasan: mouse capture mematikan seleksi
    native; VTE (GNOME/XFCE Terminal) tidak mendukung OSC 52 dan bisa mencetak sekuensnya.
18. **Sandbox Windows tahap awal = path policy + approval wajib untuk shell**, dilaporkan jujur di `/doctor`. Bila sandbox OS tidak
    tersedia, tingkat approval dinaikkan, bukan diturunkan.
19. **Gambar masuk lewat clipboard native / `Alt+V` / `/paste-image` / `@path`**, bukan lewat paste terminal (hanya teks).
20. **CI native 3 OS adalah bukti perilaku; `just platforms` hanya cek kompilasi.** Agent dilarang mengklaim "teruji di macOS/Windows"
    bila hanya dijalankan di Linux.
21. **5 Des 2026 — Provider memakai kontrak stream netral di `protocol`; adapter menerjemahkan format vendor.** Retry hanya mengulang
    pembukaan request sampai respons HTTP diterima. Setelah delta mulai dikirim, error diteruskan tanpa membuka ulang stream
    agar output parsial tidak terduplikasi. Parser SSE membatasi ukuran baris dan event.
22. **5 Des 2026 — Provider HTTP memakai reqwest dengan rustls.** `aws-lc-sys` memerlukan toolchain C untuk target asing, sehingga
    `loom-provider` dikecualikan dari cross-check cepat; build dan tes provider tetap dicakup oleh CI native per OS.
