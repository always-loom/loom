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
23. **5 Des 2026 — Konfigurasi menggabungkan global → proyek → `.env` → environment proses tanpa memutasi environment proses.**
    Ini mempertahankan prioritas environment yang mudah diprediksi sekaligus membuat pemuatan deterministik untuk tes. API key
    hanya dirujuk lewat nama variabel `api_key_env`, dan tampilan Debug meredaksi nilai; alternatif menulis secret langsung di
    TOML ditolak.
24. **5 Des 2026 — Migrasi konfigurasi versi 0 ke versi 1 menambahkan versi saat file dibaca, sedangkan harga model dipetakan
    ke `Catalog` dari crate `models`.** `config` berada di lapisan fondasi dan tidak bergantung ke `models`; arah dependensi ini
    menjaga batas arsitektur. Konfigurasi versi lebih baru ditolak agar tidak diam-diam kehilangan opsi.
25. **5 Des 2026 — Shell tool terkunci kecuali pemanggil memberikan izin eksplisit; pembatalan/timeout menghentikan process group
    atau Windows Job Object melalui `command-group`.** Batas izin terlihat pada kontrak tool; sandbox OS diterapkan oleh
    `loom-sandbox`, sementara peminta approval runtime dihubungkan oleh agent loop.
26. **5 Des 2026 — Permission manager bergantung pada `protocol::Approval`, bukan `runtime`; approval sekali pakai dikonsumsi
    oleh request tool yang cocok, sedangkan approval sesi dibatasi pada tool, aksi, dan resource yang sama.** Agent loop roadmap 1.7
    menjadi penghubung dengan `ApprovalBroker`, menjaga arah dependensi.
27. **5 Des 2026 — Landlock dijalankan pada thread launcher khusus, bukan thread aplikasi; filesystem dan TCP/UDP memakai
    persyaratan ABI v10 hard dan eksekusi ditolak bila penerapan tidak penuh.** Landlock melekat pada thread serta turunannya,
    sehingga membatasi worker thread aplikasi dapat membatasi proses Loom sendiri. macOS memakai profil Seatbelt melalui
    `sandbox-exec` deprecated dan Windows melaporkan path-policy-only; keduanya tidak mengklaim isolasi OS yang tidak ada.
28. **5 Des 2026 — Prompt dibangun deterministik dari instruksi dasar, `AGENTS.md` di akar proyek, skema tool, dan konteks runtime.**
    File instruksi dibatasi 64 KiB dan symlink yang keluar dari akar proyek ditolak. Compaction memakai estimator token yang
    sudah ada di `models`, mempertahankan pesan terbaru, dan menyiapkan permintaan ringkasan tanpa memanggil provider; agent loop
    roadmap 1.7 bertanggung jawab menjalankan ringkasan dan mengganti riwayat.
29. **5 Des 2026 — Session store mempertahankan migrasi v1/v2 dan menambah v3 untuk blok pesan terstruktur.** Kolom `content`
    tetap berisi teks yang dicari FTS5, sedangkan blok terserialisasi dengan penanda format disimpan terpisah; pesan legacy
    yang belum memiliki kolom blok tetap dibaca sebagai teks. Pencatatan usage dan ekspor menggunakan model netral `protocol`.
    Estimasi biaya menjadi `None` bila harga salah satu model tidak diketahui, bukan total parsial yang menyesatkan.
30. **5 Des 2026 — Agent loop menjalankan tool secara serial dan mewajibkan `OutboundRequestGuard` untuk setiap request provider.**
    Serialisasi mencegah tool yang mengubah workspace berjalan paralel; guard wajib dipasang tanpa fallback permisif karena
    scanner konkret belum ada. Compaction mengganti riwayat dalam satu transaksi dan mempertahankan pasangan tool call/result.
    Alternatif mengirim langsung ke provider ditolak karena melanggar batas secret scanning; eksekusi paralel ditunda ke 4.2.
31. **5 Des 2026 — Core menjadi satu-satunya perakit runtime untuk CLI dan frontend berikutnya.** Core memuat config, membangun
    adapter provider, tools, SQLite, agent, dan outbound guard; frontend hanya mengirim `Op` dan membaca `Event`. Secret scanner
    memblokir pola umum secara fail-closed, dan preflight input berjalan sebelum pesan disimpan. Auth CLI hanya memeriksa
    environment; keyring/OAuth, audit log, budget, serta deteksi secret menyeluruh tetap ditunda ke roadmap 4.5/4.6.
