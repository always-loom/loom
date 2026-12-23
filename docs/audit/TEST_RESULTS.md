# Nonius — Hasil pengujian

Perintah Rust dijalankan terhadap salinan HEAD dan Lokal. Lingkungan native adalah Arch Linux x86_64 dengan Rust 1.100.1. Mulai dari target build kosong. Retry memakai registry Cargo sementara dan pemeriksaan terkunci dengan `CARGO_NET_OFFLINE=true` setelah `cargo fetch --locked`. Runner membatasi satu build job per proses dan menonaktifkan debug symbols pada profil dev/test untuk menekan penggunaan ruang. Build release memakai profil repository/default Cargo. Durasi mengikuti waktu dinding, dibulatkan ke detik untuk pemeriksaan Cargo. Tanda — berarti belum ada hasil. Exit 124 berarti harness mencapai batas waktu.

## G2 — Build dan tes

| Skenario | Perintah | Snapshot | Exit / durasi | Ekspektasi dan aktual | Status |
|---|---|---|---|---|---|
| Inventaris package | `cargo metadata --no-deps --locked --format-version=1` | HEAD / Lokal | 0 / <1 s, 0 / <1 s | Workspace dapat dibaca; 37 package | PASS |
| Format | `cargo fmt --all -- --check` | HEAD / Lokal | 0 / 7 s, 0 / 1 s | Tidak ada diff format | PASS |
| Build awal offline | `cargo build --workspace --release --locked` | HEAD / Lokal | 101 / 19 s, 101 / 7 s | Cache host tidak dapat resolve `sse-stream`; kompilasi belum berjalan | UNVERIFIED build |
| Build awal online | `cargo build --workspace --release --locked` | HEAD / Lokal | 101 / 7 s, 101 / 1 s | Cache host gagal membaca `.cargo-ok`, `os error 117`; tidak ada diagnostik Rust dari source Nonius | UNVERIFIED build |
| Registry sementara | `cargo fetch --locked` | Lokal | 0 / 42 s | Fetch terkunci berhasil | PASS |
| Graph dependency | `cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-unknown-linux-gnu` | HEAD / Lokal | 0 / 1 s, 0 / 1 s | Graph diselesaikan; `device-oauth` dan `web-tools` aktif | PASS |
| Toolchain minimum | `rustup run 1.89.0 cargo build --workspace --release --locked` | HEAD / Lokal, toolchain sementara | 101 / 43 s, 101 / 3 s | Cargo menolak graph: `notify-types@2.3.1 requires rustc 1.91` | FAIL |

### Retry dan pemeriksaan Rust lanjutan

<!-- CARGO-RESULTS-BEGIN -->

| Skenario | Perintah | Snapshot | Exit / durasi | Ekspektasi dan aktual | Status |
|---|---|---|---|---|---|
| Build release dengan registry sementara | `cargo build --workspace --release --locked` | HEAD | 124 / 800 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Build release dengan registry sementara | `cargo build --workspace --release --locked` | Lokal | 124 / 1501 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Lint all-targets | `cargo clippy --workspace --all-targets --locked -- -D warnings` | HEAD | — | Tidak dijalankan terpisah dalam anggaran audit | UNVERIFIED |
| Lint all-targets | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Lokal | 124 / 1000 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Unit dan integrasi | `cargo test --workspace --locked` | HEAD | — | Tidak dijalankan terpisah dalam anggaran audit | UNVERIFIED |
| Unit dan integrasi | `cargo test --workspace --locked` | Lokal | 124 / 1301 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Doctest | `cargo test --workspace --doc --locked` | HEAD | — | Tidak dijalankan terpisah dalam anggaran audit | UNVERIFIED |
| Doctest | `cargo test --workspace --doc --locked` | Lokal | 124 / 300 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Pemeriksaan produk Justfile | `just check` | HEAD | — | Tidak dijalankan terpisah dalam anggaran audit | UNVERIFIED |
| Pemeriksaan produk Justfile | `just check` | Lokal | — | Tidak dijalankan terpisah dalam anggaran audit | UNVERIFIED |
| Lint all-targets retry | `cargo clippy --workspace --all-targets --locked -- -D warnings` | HEAD | 124 / 260 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Lint all-targets retry | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Lokal | 124 / 420 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Lint cache bersama (bukti invalid) | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Lokal | 101 / 250 s | E0599 menunjuk fungsi yang ada di snapshot Lokal. Cache berpindah antarsnapshot; hasil dikeluarkan dari penilaian kode dan diulang dengan artefak workspace baru. | UNVERIFIED |
| Lint all-targets cache khusus | `cargo clippy --workspace --all-targets --locked -- -D warnings` | HEAD | 0 / 187 s | Tidak ada warning yang ditolak | PASS |
| Lint all-targets cache khusus | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Lokal | 0 / 207 s | Tidak ada warning yang ditolak | PASS |
| Pemeriksaan Justfile cache khusus | `just check` | Lokal | 124 / 280 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Fitur library minimum | `cargo check -p nonius-auth -p nonius-tools --no-default-features --locked` | Lokal | 124 / 121 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Fitur library aktif | `cargo check -p nonius-auth -p nonius-tools --features nonius-auth/device-oauth,nonius-tools/web-tools --locked` | Lokal | 124 / 120 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Subset tes inti | `cargo test -p nonius-protocol -p nonius-runtime -p nonius-permission -p nonius-platform -p nonius-security --locked` | Lokal | 0 / 237 s | 48 lulus, 0 ignored | PASS |
| Doctest terpisah | `cargo test --workspace --doc --locked` | Lokal | 124 / 105 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Pemeriksaan Justfile pada cache lint | `just check` | Lokal | 124 / 215 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Pemeriksaan Justfile terpisah | `just check` | Lokal | 124 / 180 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |
| Cross-target retry | `just platforms` | Lokal | 124 / 330 s | Tidak selesai dalam batas runner; bukti kompilasi atau pengujian parsial | UNVERIFIED |

<!-- CARGO-RESULTS-END -->

Pemeriksaan fitur mencakup mode tanpa fitur pada library `nonius-tools` dan `nonius-auth`, fitur masing-masing, serta graph CLI gabungan. Graph gabungan terkonfirmasi. Verifikasi kompilasi dan tes per kombinasi selain yang tercantum masih UNVERIFIED. Tidak ditemukan literal `#[ignore]` melalui pencarian awal source Nonius. Flakiness dan coverage belum diukur dengan alat pengulangan/instrumentasi.

## G3, G4, G7, G8 — CLI/Linux, provider, dan failure handling

**Lingkup pengamatan awal.** Binary GNU x86_64 yang sudah ada sebelum audit disalin ke home/fixture kosong. Ia menunjukkan label commit yang sama, tetapi hash build dari sumber yang diaudit belum terbukti ekuivalen. Baris bertanda **PASS pengamatan** hanya berlaku untuk binary itu. Mock menjalankan adapter HTTP/SSE sebenarnya dengan jawaban yang telah ditentukan. Skenario model generatif dicatat terpisah.

| Skenario | Perintah atau metode | Exit / durasi | Ekspektasi dan aktual | Status |
|---|---|---|---|---|
| Startup dan link runtime | `nonius --version`, `nonius --help`, `file`, `ldd`, `readelf --version-info` | 0; 10 pengukuran per flag | Help tersedia dan versi 0.1.0; ELF GNU dynamic. Ukuran dan waktu di [EVIDENCE.md](EVIDENCE.md) | PASS pengamatan |
| Quickstart lokal | `nonius setup --model audit-model`, `nonius config`, `nonius doctor`, `nonius auth` | 0 untuk keempat perintah; 0,014–0,085 s per perintah | Setup membuat TOML proyek; config memilih Ollama dan doctor menampilkan kemampuan sandbox | PASS pengamatan |
| TUI Linux pada PTY | `nonius` dengan konfigurasi lokal, resize 100×28 → 100×30 dan Ctrl+C dua kali | 0 / 1,935 s | Masuk dan keluar alternate screen; atribut termios setelah exit sama dengan awal | PASS pengamatan |
| Denial noninteraktif | `nonius exec 'Audit fixture' --output-format stream-json`, stdin bukan TTY; mock mengusulkan write | 0 / 2,728 s pada repeat | File tidak dibuat, denial tampil, dua request | PASS pengamatan |
| Multi-tool deterministik, 2 run | Perintah yang sama dalam PTY, tujuh tool calls: glob, grep, read, shell, edit, write, shell | 0 / 14,068 s dan 0 / 9,645 s | Empat approval disetujui. Fixture test exit 1 sebelum edit, exit 0 setelah edit, file baru persis sesuai fixture. 16 pesan sebelum resume; SQLite 61.440 byte | PASS pengamatan |
| Resume setelah turn | `nonius resume`, lalu `nonius resume <id>` dan satu prompt lanjut dari stdin | 0 dalam kedua run | Sesi terdaftar dan prompt lanjut memakai riwayat. Total sembilan request termasuk resume per run | PASS pengamatan |
| Config rusak / SQLite rusak | `nonius config` dengan TOML invalid; `nonius resume` dengan file DB sintetis invalid | 1 / 0,505 s dan 1 / 0,503 s | Error parse TOML, error SQLite `file is not a database`, proses keluar | PASS pengamatan |
| Provider 401 / 404 | HTTP loopback, status sintetis via `nonius exec` | 1 / 2,223 s dan 1 / 3,169 s pada repeat | Satu request per kasus dan turn gagal terkontrol. Percobaan awal kasus 401 melebihi budget harness 12 s; penyebab tidak terisolasi | PARTIAL |
| Provider 429 | HTTP loopback menjawab 429 dua kali, lalu SSE sukses | 0 / 4,830 s pada repeat | Tiga request dan proses sukses | PASS pengamatan |
| Malformed / SSE terpotong | HTTP loopback memberi JSON salah format atau berhenti sebelum Finished | 1 / 3,080 s dan 1 / 3,429 s | Kedua proses gagal; SSE terpotong melaporkan bahwa Finished belum diterima | PASS pengamatan |
| SIGINT ketika provider menunggu | Fixture server loopback menunda respons, kirim SIGINT setelah request | 1 / 1,482 s, 33 ms dari SIGINT sampai exit pada repeat | Event interrupted dengan satu request. Percobaan awal belum mencapai fixture dalam batas waktu harness | PARTIAL |

### Pemeriksaan tambahan

<!-- RUNTIME-RESULTS-BEGIN -->

| Skenario | Perintah atau metode | Exit / durasi | Ekspektasi dan aktual | Status |
|---|---|---|---|---|
| Cancel saat dialog approval | PTY, SIGINT pada prompt write sintetis | Tetap aktif setelah 1,5 s; setelah jawaban n exit 0 | Prompt menahan cancel sampai input diterima. File tidak tercipta | FAIL pengamatan F-023 |
| Pencarian fixture 3.000 file | `resource.py`, glob + grep, 1.532.499 byte | 0 / 6,185 s | Sentinel ditemukan; 3 HTTP request. Durasi end-to-end termasuk fixture dan mock | PASS pengamatan |
| Empat sesi bersamaan | `resource.py`, 4 proses satu `NONIUS_HOME`; 3 pengulangan | Semua proses 0, 4,899–6,268 s per batch | Empat sesi tersimpan setiap run; tidak terlihat lock error di sampel | PASS pengamatan |
| Model lokal (existing) | Bubblewrap network namespace, llama.cpp b13059 dan Qwen3-0.6B Q8_0 | 1, 1, 1 / 2.634 s, 0.114 s, 0.791 s | 0/3 tugas tuntas; sandbox pembungkus tidak menyediakan root CA sehingga builder provider gagal sebelum request; diulang dengan trust store. | UNVERIFIED G4 |
| Model lokal (existing-certs) | Bubblewrap network namespace, llama.cpp b13059 dan Qwen3-0.6B Q8_0 | 1, 1, 1 / 105.281 s, 105.288 s, 105.303 s | 0/3 tugas tuntas; 0 event tool yang tercatat; model dan endpoint hidup. | UNVERIFIED G4 |
| Model lokal (existing-short) | Bubblewrap network namespace, llama.cpp b13059 dan Qwen3-0.6B Q8_0 | 1 / 245.274 s | 0/1 tugas tuntas; 0 event tool yang tercatat; model dan endpoint hidup. Kontrol provider langsung menghasilkan OK; worker memproses prompt Nonius hingga batas harness. | UNVERIFIED G4 |

<!-- RUNTIME-RESULTS-END -->

Jalankan harness lewat `python3 /var/tmp/nonius-audit.6Xj1Lh/runtime.py <binary>` dan `python3 /var/tmp/nonius-audit.6Xj1Lh/tui.py <binary>` selama salinan sementara tersedia. Harness mengatur `HOME`/ `NONIUS_HOME` terpisah dan menggunakan output sintetis. Durasi harness repeat 48 s. Durasi skenario termasuk setup/teardown fixture, sehingga berbeda dari waktu komputasi Nonius murni. Observasi G7 yang belum diverifikasi meliputi retry exhaustion di frontend, disk penuh, gangguan koneksi pada host berbeda, lock/concurrent writer, restart saat menulis, volume filesystem berbeda, dan recovery setelah kill paksa. G8 belum mengukur cold startup, penggunaan CPU/RSS idle dan aktif, scaling pencarian pada repository produksi, compaction history panjang, latensi TUI, storage growth, dan efektivitas cache.

## G5–G6 — Scanner dan pemeriksaan izin

| Skenario | Perintah | Lingkungan | Exit / durasi | Ekspektasi dan aktual | Status |
|---|---|---|---|---|---|
| Secret history | `gitleaks git --log-opts='HEAD -- . <pathspec exclusions>' --redact=100 .` | Git history produk, 43 commit dengan pengecualian pipeline/website | 0 / 14 s | 0 match dari rule aktif | PASS untuk scan |
| Secret snapshot | `gitleaks dir --redact=100 <salinan-Lokal>` | File produk Lokal | 0 / 2 s | 0 match dari rule aktif | PASS untuk scan |
| RustSec | `cargo audit --file Cargo.lock --db <db> --no-fetch` | HEAD / Lokal, cache sementara | 1 / 1 s, 1 / 1 s | Ekspektasi 0 advisory aktif, ditemukan 2 vulnerability dan 5 unmaintained | FAIL |
| Dependency policy | `cargo deny --locked --offline check` | HEAD / Lokal, default policy | 5 / 3 s, 5 / 35 s | Sources dan bans lulus; advisories dan licenses gagal. Tidak ada policy lisensi proyek | FAIL audit default |
| Kontrol standar Linux | Alur normal PTY, penolakan noninteraktif, dan shell fixture pada tabel runtime | Linux GNU, binary pengamatan | Lihat tabel runtime | Tool standar menampilkan approval, denial menahan write sintetis, shell normal bisa menjalankan fixture | PARTIAL |
| Boundary security | Telaah source policy, hook, subprocess, file, MCP, checkpoint dan persisten | HEAD / Lokal | — | Invarian tertentu gagal secara statis; pengujian negatif keamanan belum dikonfirmasi runtime | FAIL statis; cek runtime UNVERIFIED |

## G9–G12 — Platform, installer, dan sumber distribusi

| Skenario | Perintah | Lingkungan | Exit / durasi | Ekspektasi dan aktual | Status |
|---|---|---|---|---|---|
| Cross-target awal | `just platforms` | HEAD / Lokal, Rust std tiga target ada | 101 / 9,419 s; 101 / 7,058 s | Gagal resolve di Windows GNU karena cache awal; target berikut belum dicapai | UNVERIFIED runtime dan build penuh |
| Cross-target retry | `just platforms` | Lokal, cache sementara | Lihat hasil Cargo | Hanya subset crate serta tiga compiler target; tidak menjalankan binary | UNVERIFIED native |
| Syntax installer POSIX | `sh -n install.sh` | Kandidat Lokal, Linux | 0 / <1 s | Syntax valid | PASS |
| PTY installer | `env -i PATH=/usr/bin:/bin HOME=<temp> TMPDIR=<temp> python3 tests/install/terminal.py -v` | Kandidat Lokal Linux, HTTPS fixture | 0 / 11,986 s | 3 tes lulus. Terminal lebar 40/80/200 dan dumb, prompt, Ctrl+C exit 130, cursor dan temp cleanup | PASS fixture |
| Status HTTP dan digest | `python3 /var/tmp/nonius-distro.1NIkjp/audit_installer.py` | Kandidat Lokal Linux, HTTPS loopback dan executable sintetis | Harness 0 / 8 s pada repeat | Latest/repeat/force exit 0; 404, disconnect dan redirect exit 4; checksum salah exit 5; arsip rusak exit 1. Hash executable sebelumnya tetap. | PASS fixture |
| Lifecycle POSIX | Perintah harness sama | Kandidat Lokal Linux, temporary prefix | Termasuk total 8 s | Bad args exit 2; dry-run, pin upgrade/downgrade, repeat PATH dan uninstall exit 0; purge tanpa konfirmasi exit 2, purge terkonfirmasi di temp exit 0 | PASS fixture |
| Packaging enam target | `CARGO_TARGET_DIR=<fixture> python3 scripts/package_release.py v0.1.0 --target <triple> --output <temp>` | Lokal, data executable dummy | 0 / 0,153–1,818 s per target; tag tidak cocok exit 1 | Nama archive dan member sesuai script; tanda tangan executable dan runtime tidak teruji | PASS untuk struktur fixture |
| Release publik | GitHub REST `releases`, `releases/latest`, `tags` | Read-only metadata GitHub | HTTP 200, 404, 200 | Daftar rilis dan tag kosong. Tidak ada archive publik untuk uji distribusi | UNVERIFIED distribusi publik |
| Windows/macOS/ARM64/musl | Runtime native dan installer | Tidak ada host target yang diuji dalam audit | — | PowerShell, Windows ARM64, macOS Intel/Apple Silicon, Linux ARM64 dan paket musl belum diuji dalam lingkungan native yang relevan. | UNVERIFIED |
| Source install, update CLI, rollback | Instalasi dari source dan penggantian binary/DB | Salinan produk | — | Setup lokal sudah disimulasikan. Belum ada uji end-to-end paket kandidat bersih, update CLI, atau downgrade database | UNVERIFIED |
| Manual UX dan layanan eksternal | Clipboard native, gambar/PDF, OAuth/keyring, ACP/IDE, gateway | Terbatas ke mekanisme yang diuji di Linux | — | Perlu display/terminal/OS, fixture file, akun uji dan integrasi yang relevan | UNVERIFIED |

ShellCheck, PowerShell/PSScriptAnalyzer, dan Bats tidak tersedia. `sh -n`, harness Python, fixture HTTPS dan inspeksi arsip dipakai sebagai bukti subset. Keberhasilan fixture tidak menggantikan pemeriksaan native dan pengunduhan artefak rilis yang identik.
