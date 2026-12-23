# Nonius — Audit kesiapan deployment

**Verdict untuk ketiga target: NOT READY.** Target utama adalah Public Alpha / Beta. Analisis kode membuktikan bahwa konfigurasi proyek dapat mengubah kebijakan eksekusi, hook berjalan di luar launcher sandbox sebelum approval, dan checkpoint dapat mengubah atau menghapus file tanpa approval. Kedua lockfile juga memuat dua advisory RustSec pada `serde_json`. Untuk distribusi publik, keseluruhan platform yang diklaim, artefak rilis publik, serta kelengkapan atribusi belum terverifikasi.

## Identitas audit

| Atribut | Nilai |
|---|---|
| Tanggal lingkungan | 8 Desember 2026, WIB |
| Repository | `pandhu-rendra/nonius`, checkout `/home/rendra/nonius` |
| Branch dan commit | `main`, `f343e861ebd049415e46e3c37efca58f85c7a3e0` |
| Versi | `0.1.0` di kedua snapshot |
| Snapshot | **HEAD** adalah sumber committed. **Lokal** memuat perubahan pemilik pada 50 path terlacak dan 19 path untracked saat penemuan awal. Installer, packager, dan `LICENSE` hanya ada di Lokal. Bukti Lokal berlaku untuk snapshot audit itu, tanpa identitas commit tersendiri. |
| Lingkungan | Arch Linux x86_64, kernel 7.3.6-arch1-2, glibc 2.44, AMD A9-9420 dua core, RAM 6,4 GiB, Rust dan Cargo 1.100.1 |
| MSRV | Manifest mendeklarasikan 1.89. Graph Linux memuat `notify-types 2.3.1` dengan MSRV 1.91. Build terkunci dengan Rust 1.89.0 gagal pada kedua snapshot dengan exit 101. |
| Workspace | 32 library, 5 frontend, 37 package. Binary `nonius`, `nonius-exec`, `nonius-tui`, `nonius-server`, dan `nonius-gateway`. Feature Nonius `nonius-auth/device-oauth` dan `nonius-tools/web-tools` aktif lewat Core pada jalur CLI. |
| Tools dan skill | Git, rg, Rust/Cargo, just, Bash, Python, Gitleaks, cargo-audit 0.23.0, cargo-deny 0.22.3, GitHub REST read-only. Skill `pre-release-review` dipakai untuk telaah rilis dan pengelolaan snapshot. Dua referensi internal skill absen dari direktori instalasi. Tiga subagent membantu telaah keamanan, arsitektur/fitur, dan distribusi. Auditor utama memeriksa bukti sumber dan hasil pengujian yang mendasari verdict. |
| Akses | Terminal dan konektor GitHub tersedia. Konektor CI, Bitrise, Cloudflare, dan aplikasi lain tidak diperlukan. Docker CLI tersedia, tetapi socket daemon tidak ada saat diperiksa. Bubblewrap dipakai sebagai isolasi tambahan untuk model lokal. |

Audit mencakup runtime dan distribusi Nonius. Verifikasi CircleCI merupakan informasi dari pemilik. Website, konfigurasi dan pipeline CI, serta deployment berada di luar lingkup. Pengujian memakai salinan sumber, cache sementara, dan fixture sintetis. Temuan keamanan produk didasarkan pada telaah defensif; skenario runtime berfokus pada perilaku biasa dan kegagalan non-destruktif.

Jalur agen menjalankan konfigurasi TOML dan environment, menyiapkan provider, lalu mengoordinasikan tool dan SQLite melalui Core/Runtime. Build source memerlukan Rust dan toolchain C untuk komponen seperti SQLite bundled serta AWS-LC. Git dipakai untuk checkpoint/worktree, npm atau Git untuk jalur pemasangan extension tertentu, dan tool LSP memerlukan language server yang dikonfigurasi. Dukungan clipboard bergantung pada OS dan terminal. Kandidat installer menawarkan enam triple; bukti runtime audit dibatasi pada GNU x86_64 Linux. [Matriks fitur](FEATURE_MATRIX.md) · [Bukti](EVIDENCE.md)

## Verdict per target

| Target | Verdict | Dasar keputusan |
|---|---|---|
| A — Private / Internal | **NOT READY** | F-001–F-003 dan F-008 berlaku pada jalur inti. F-009 memerlukan patch dependensi. Penerimaan tugas coding multi-tool dengan model sungguhan memerlukan bukti G4. |
| B — Public Alpha / Beta | **NOT READY** | Blocker A, ditambah belum adanya artefak rilis yang dapat diunduh, dukungan platform yang belum dibuktikan, dan atribusi distribusi yang belum lengkap. |
| C — Public Stable | **NOT READY** | Blocker A/B, ditambah lifecycle update/rollback dan verifikasi reliability lintas platform yang belum lengkap. |

## Gate

| Gate | HEAD | Lokal | Severity tertinggi yang relevan | Bukti utama |
|---|---|---|---|---|
| G1 — Arsitektur | PARTIAL | PARTIAL | MAJOR | Jalur Core → Runtime → Agent → provider/tool/SQLite ditemukan. Persistensi batch tool dan antrean perlu perbaikan. F-020, F-021. |
| G2 — Build dan tes | FAIL | FAIL | MAJOR | Format, metadata, dan Clippy lulus pada kedua snapshot. Sebanyak 48 tes subset lulus di Lokal. Build pada Rust 1.89.0 yang dideklarasikan gagal karena graph memerlukan 1.91. Riwayat build/tes dan batas lingkungan tercatat di [TEST_RESULTS.md](TEST_RESULTS.md). |
| G3 — Kelengkapan fungsional | FAIL | FAIL | MAJOR | Gateway Plan tidak menyelesaikan dialog, remote plugin install menolak staging, dan resume tidak terikat workspace asal. F-022–F-025. |
| G4 — Tugas agent nyata | UNVERIFIED | UNVERIFIED | BLOCKER | Mock menyelesaikan workflow deterministik pada binary observasi. Model lokal menjawab request kontrol, sementara penerimaan workflow nyata belum terpenuhi. F-010. |
| G5 — Threat model dan security | FAIL | FAIL | BLOCKER | Konfigurasi, hook, egress, checkpoint, dua advisory terkunci. F-001–F-009. |
| G6 — Permission dan sandbox | FAIL | FAIL | BLOCKER | Approval dan launcher tidak mencakup semua jalur. F-001–F-006, F-008. |
| G7 — Reliability | PARTIAL | PARTIAL | MAJOR | Retry dan error handling ada. Interupsi tool batch, cancel saat approval, dan deadline provider perlu perbaikan. F-011, F-020, F-023, F-024. |
| G8 — Resource efficiency | PARTIAL | PARTIAL | INFO | Batas output dan ukuran event dapat ditelusuri. Ukuran dan startup lokal dicatat dengan provenance. Active RSS, throughput, dan beban representatif belum diukur. |
| G9 — Kompatibilitas | UNVERIFIED | UNVERIFIED | BLOCKER B/C | Pemeriksaan cross-target hanya subset. Paket target distribusi membutuhkan validasi native. F-004, F-030. |
| G10 — Distribusi | FAIL | FAIL | BLOCKER B/C | HEAD tidak punya installer. Fixture shell Lokal memberi bukti parsial. GitHub Releases kosong saat diperiksa. F-031, F-035. |
| G11 — Dokumentasi | FAIL | FAIL | MAJOR | Klaim autentikasi dan prasyarat sandbox tidak selaras dengan kode atau mudah terlewat pada quickstart. F-032, F-036. |
| G12 — Lisensi dan rilis | FAIL | PARTIAL | BLOCKER B/C | HEAD tanpa deklarasi/teks lisensi. Kandidat Apache-2.0 memiliki teks lisensi sendiri; atribusi dependensi dan dokumen rilis perlu penyelesaian. F-033, F-034. |

## Ringkasan temuan dan risiko tersisa

- **12 Blocker** — F-001, F-002, F-003, F-004, F-006, F-008, F-009, F-010, F-030, F-031, F-033, F-035.
- **10 Major** — F-005, F-007, F-011, F-020, F-022, F-023, F-024, F-025, F-032, F-036.
- **2 Minor** — F-021, F-034.
- **0 Info.**

Total 24 temuan, masing-masing dihitung satu kali dengan severity tertinggi. F-035 adalah Major untuk B dan Blocker untuk C. F-004 serta F-006 bergantung pada cakupan platform atau fitur.

Sebagian kasus keamanan terbukti secara statis dari urutan tindakan dan cakupan pemeriksaan. Dampak pada host, OS, provider, volume filesystem, dan frontend tertentu masih membutuhkan verifikasi native. Identitas artefak lokal yang sudah ada sebelum audit belum dapat dikaitkan dengan snapshot. Hasil pengamatan atas artefak tersebut memiliki bobot pendukung.

Bukti yang masih diperlukan mencakup provider LLM nyata untuk workflow penuh, runtime native selain host Linux GNU, clipboard dan pemulihan terminal, keyring/OAuth dengan akun uji, PowerShell installer, update/downgrade dan migrasi rollback, beban besar dan crash recovery, serta inventaris lisensi binary yang dapat direproduksi. [TEST_RESULTS.md](TEST_RESULTS.md)

## Langkah berikutnya

1. Enforce konfigurasi tepercaya, approval, sandbox dan batas data pada lapisan eksekusi. Perbarui `serde_json` ke versi yang memperbaiki kedua advisory dan ulangi pemindaian.
2. Perbaiki persistensi batch tool, binding workspace saat resume, dan pembatalan. Jalankan tugas multi-tool berulang dengan provider yang diizinkan.
3. Tetapkan lintasan rilis pertama Linux saja jika pemilik menyetujuinya. Pilih satu artefak, satu provider, dan fitur minimum. Verifikasi checksum, instalasi bersih, lisensi, serta rute instalasi versi pra-rilis.
4. Audit ulang commit kandidat dengan kriteria terukur. Perluas cakupan setelah target yang diklaim memiliki bukti native.

[Matriks fitur](FEATURE_MATRIX.md) · [Keamanan](SECURITY_REPORT.md) · [Hasil tes](TEST_RESULTS.md) · [Bukti](EVIDENCE.md) · [Rencana perbaikan](REMEDIATION_PLAN.md)
