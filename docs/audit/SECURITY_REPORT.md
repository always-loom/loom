# Nonius — Audit keamanan

**G5 dan G6: FAIL.** Pada default `workspace-write`, tool biasa memeriksa izin sebelum eksekusi. Hook dan checkpoint memiliki jalur eksekusi sendiri dengan kontrol yang kurang. Konfigurasi proyek juga dapat mengubah kebijakan yang seharusnya dikendalikan pengguna.

Bukti di bawah berasal dari penelusuran source pada commit `f343e861ebd049415e46e3c37efca58f85c7a3e0` dan snapshot lokal. Jalur inti yang disorot berlaku pada keduanya. Referensi baris menunjukkan snapshot lokal. Penambahan helper setup menggeser beberapa baris `crates/core/src/lib.rs` sebanyak delapan baris sejak HEAD. Status FAIL menunjukkan ketidaksesuaian yang dapat ditentukan dari jalur kode. Verifikasi runtime terhadap skenario keamanan di bawah tetap UNVERIFIED. Kolom reproduksi berisi pemeriksaan source, dan perintah verifikasi ditujukan untuk regresi setelah perbaikan. Hasil scanner dan pengujian yang benar-benar dijalankan ada di [TEST_RESULTS.md](TEST_RESULTS.md) dan [EVIDENCE.md](EVIDENCE.md).

## Threat model

Nonius berjalan dengan hak akun lokal, mengirim konteks ke provider, dan dapat menjalankan subprocess. Aset utamanya adalah isi workspace, perubahan yang belum di-commit, kredensial akun, sesi SQLite, catatan memori, snapshot, dan konfigurasi. Provider dan server MCP merupakan tujuan pengiriman data terpisah. Berkas proyek, konfigurasi proyek, output tool, hasil web, hasil subagent dan paket pihak ketiga dapat berasal dari pihak yang berbeda dengan pengguna yang menyetujui sesi.

| Batas kepercayaan | Permukaan dan risiko | Kontrol yang terlihat di source |
|---|---|---|
| Pengguna → workspace yang diambil dari pihak lain | `nonius.toml`, `.env`, instruksi proyek, skill, custom command. Proyek dapat mengubah konfigurasi berhak tinggi. | Loader memvalidasi format. Otorisasi asal konfigurasi belum ada pada jalur yang ditinjau. F-001. |
| Model → operasi lokal | Shell, file, hooks, checkpoint, LSP dan subagent. Instruksi dalam data dapat mendorong tool call yang merusak atau mengungkap data. | Izin dievaluasi pada tool standar. Tool memakai jalur eksekusi yang berbeda. F-002, F-003, F-005 dan F-008. |
| Agent utama → subagent | Sesi disimpan terpisah, provider dan registry dipakai bersama. Worktree bersifat opsional dan dapat mengubah metadata Git. | Konfigurasi dasar disalin, tool approval diteruskan atau ditolak jika handler absen. Registry bersama dan hook perlu diuji untuk efek lintas worktree. [subagent.rs](../../crates/agent/src/subagent.rs#L403). |
| Proses Nonius → child lokal | Subprocess dapat membaca environment dan data yang masih dapat dijangkau oleh sandbox. Dependency command berasal dari lingkungan host. | Linux memakai Landlock, macOS memakai Seatbelt. Windows memakai path policy di tingkat aplikasi. F-002, F-003, F-004. |
| Nonius → provider, web, MCP dan layanan chat | Konten proyek, output, lampiran, kunci dan data lintas sesi. Konten eksternal dapat berisi instruksi yang tidak berwenang. | Guard teks pada permintaan LLM. `web_fetch` memvalidasi HTTPS dan DNS, menambatkan alamat, menonaktifkan proxy dan redirect. Bukti dinamis SSRF, prompt injection, gateway dan OAuth masih dibutuhkan. F-001, F-006, F-007. [web_fetch.rs](../../crates/tools/src/web_fetch.rs#L59). |
| Pengguna lokal → data persisten | Sesi, checkpoint, memori, audit log, token OAuth dan keyring. Risiko akses akun lokal lain atau pengungkapan setelah resume. | Guard input awal, redaksi log dan API key Debug, keyring opsional. Penyimpanan OAuth memakai mode Unix eksplisit untuk file baru. F-007. [secrets.rs](../../crates/security/src/secrets.rs#L57) · [oauth.rs](../../crates/mcp/src/oauth.rs#L128). |
| Client → server Nonius | Permintaan, tool approval dan output sesi melewati WebSocket lokal. | Hanya bind loopback, bearer token, batas koneksi dan ukuran pesan, serta penolakan approval cakupan sesi melalui WS. Isolasi pengguna dan perilaku runtime masih UNVERIFIED. [server/main.rs](../../frontends/server/src/main.rs#L12) · [routes.rs](../../frontends/server/src/routes.rs#L23) · [events.rs](../../frontends/server/src/events.rs#L39). |

## Permission dan sandbox

| Platform | Jalur normal dari source | Batas dan fallback | Status |
|---|---|---|---|
| Linux | Shell, custom tool, dan MCP stdio memilih `SandboxLaunch`. Landlock diterapkan sebelum child dibuat dengan hard requirement dan pemeriksaan `FullyEnforced` serta `no_new_privs`. | Membolehkan read host pada `/` dan write pada workspace sesuai policy. Kegagalan kemampuan kernel membatalkan peluncuran. Policy `full` menonaktifkan isolasi. Kontrol khusus pada path hook dan checkpoint tetap gagal. | PARTIAL untuk mekanisme backend. FAIL untuk G6. [policy.rs](../../crates/sandbox/src/policy.rs#L47) · [linux.rs](../../crates/sandbox/src/linux.rs#L24). |
| macOS | Launcher membungkus command dengan `sandbox-exec -p`; profil mengizinkan proses dan read filesystem dengan pembatasan write workspace. | Launcher gagal bila executable/profil gagal. Perlindungan baca host kurang. Runtime, child, dan efek volume peka kapitalisasi UNVERIFIED. | PARTIAL untuk pemeriksaan implementasi. [macos.rs](../../crates/sandbox/src/macos.rs#L7). |
| Windows | `PathPolicyOnly` meneruskan executable asli. PermissionManager meminta approval command, termasuk pada `full` ketika aturan command mengizinkan. | Child yang diizinkan berjalan tanpa isolasi filesystem/jaringan OS. `doctor` mengungkap batas ini. Runtime native dan pewarisan Job Object tetap UNVERIFIED. | FAIL untuk isolasi child. [policy.rs](../../crates/sandbox/src/policy.rs#L54) · [rules.rs](../../crates/permission/src/rules.rs#L232) · [core/lib.rs](../../crates/core/src/lib.rs#L1064). |

Izin satu kali dikonsumsi saat eksekusi, sedangkan approval sesi disimpan di memori berdasarkan tool, aksi, dan resource. `Deny` tidak menambahkan entri dan eksekusi tool berhenti ketika izin ditolak. Approval cakupan workspace atau persisten untuk tool standar tidak ditemukan di jalur ini. MCP menyimpan status server yang sudah disetujui pada manager di Core dan dapat dipakai kembali oleh sesi yang berbagi Core. Build mode hanya membuka tool yang disediakan registry. Plan mode tidak mengirim tool kepada model sebelum persetujuan rencana. Implikasi `full` perlu diuji sebagai pilihan pengguna secara eksplisit. [rules.rs](../../crates/permission/src/rules.rs#L65) · [tools/lib.rs](../../crates/tools/src/lib.rs#L204) · [mcp/manager.rs](../../crates/mcp/src/manager.rs#L303) · [agent/loop.rs](../../crates/agent/src/loop.rs#L166).

## F-001 — Konfigurasi proyek mengambil alih keputusan pengguna

- **Gate, severity, target, status, confidence** — G5/G6 · BLOCKER · A/B/C · FAIL · Tinggi.
- **Komponen dan file** — [ConfigPaths](../../crates/config/src/paths.rs#L16) · [ConfigLoader](../../crates/config/src/lib.rs#L659) · [from_raw](../../crates/config/src/lib.rs#L776) · [CoreBuilder](../../crates/core/src/lib.rs#L715).
- **Deskripsi dan bukti** — Perintah normal menemukan konfigurasi di cwd, kemudian merge konfigurasi proyek di atas konfigurasi global. Nilai hasil merge mengendalikan sandbox, hook, custom tool, server MCP dan provider. Router memasang endpoint dari konfigurasi pada provider yang juga menerima API key teresolusi. Tidak ada keputusan kepercayaan pada jalur loader tersebut. [router.rs](../../crates/provider/src/router.rs#L144).
- **Pemeriksaan source** — Ikuti asal berkas di `ConfigPaths::from_roots`, kebijakan merge di `ConfigLoader::load_with_env`, dan konsumsi hasil di `CoreBuilder::discover` serta router provider.
- **Ekspektasi dan perilaku aktual** — Kebijakan dari konfigurasi pengguna seharusnya bertahan saat membuka proyek baru, dengan keputusan eksplisit untuk pengaturan proyek berisiko. Nilai proyek saat ini dapat menimpa kebijakan global.
- **Akar dan dampak** — Provenans dan tingkat kepercayaan hilang saat seluruh TOML digabung. Workspace yang berasal dari pihak lain dapat memperluas hak executable atau mengubah tujuan pengiriman data dan kunci.
- **Solusi dan file** — Di `crates/config`, pisahkan pengaturan organisasi/pengguna dan proyek melalui allowlist. Blok penurunan sandbox, perubahan endpoint/kredensial, dan konfigurasi executable dari proyek sebelum ada trust store yang dikelola pengguna. Terapkan di `crates/core`, termasuk mode non-interaktif. Tampilkan asal keputusan dalam `doctor`.
- **Dependensi dan estimasi** — Dasar untuk F-002 dan F-006. L.
- **Verifikasi dan penerimaan** — Setelah menambah regresi, `cargo test -p nonius-config -p nonius-core --locked`. Konfigurasi proyek yang belum dipercaya hanya dapat memilih pengaturan yang diizinkan, hasil merge tidak menurunkan policy pengguna dan tidak mengubah tujuan kredensial. Mode headless gagal tertutup ketika trust dibutuhkan.

## F-002 — Hook memakai hak proses Nonius sebelum persetujuan tool

- **Gate, severity, target, status, confidence** — G5/G6 · BLOCKER · A/B/C · FAIL · Tinggi.
- **Komponen dan file** — [Core](../../crates/core/src/lib.rs#L1211) · [dispatch session_start](../../crates/agent/src/loop.rs#L220) · [dispatch before_tool](../../crates/agent/src/loop.rs#L432) · [HookRunner](../../crates/hooks/src/runner.rs#L148).
- **Deskripsi dan bukti** — Core menggabungkan hook konfigurasi dan plugin. Build memanggil `session_start` sebelum provider atau tool, dan `before_tool` dipanggil sebelum tool dibatasi oleh izinnya. Hook runner membuat grup subprocess langsung tanpa `SandboxLaunch`, tanpa otorisasi hook dan tanpa environment allowlist. Payload dapat mencakup argumen dan hasil tool.
- **Pemeriksaan source** — Ikuti `HookRunner::new` dari perakitan Core dan urutan `dispatch_session_start` serta `run_tool_with_hooks` sampai `Command::spawn`.
- **Ekspektasi dan perilaku aktual** — Hook yang memakai program eksternal semestinya butuh persetujuan sumber dan pembatasan yang berlaku sebelum dijalankan. Hook aktif langsung berjalan pada event yang cocok, termasuk sebelum prompt izin tool.
- **Akar dan dampak** — Dispatcher lifecycle memiliki jalur peluncuran terpisah. Script plugin atau proyek dapat memakai hak akun lokal. Penolakan tool selanjutnya tidak dapat membatalkan efek hook.
- **Solusi dan file** — Ubah `crates/hooks`, `crates/core` dan `crates/agent` agar hook eksternal memakai broker izin, launcher sandbox dan payload minimum. Pisahkan observer checkpoint internal dari subprocess. Nonaktifkan hook eksternal di profil rilis awal bila perubahan belum tersedia.
- **Dependensi dan estimasi** — F-001 dan F-003 untuk rancangan akhir. M untuk menutup jalur rilis, L untuk integrasi.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-hooks -p nonius-core -p nonius-agent --locked` setelah menambah regresi. Observer internal tetap berfungsi. Counter peluncuran pada fake launcher tetap nol untuk hook belum disetujui, policy yang menolak, dan keputusan batal.

## F-003 — Subprocess mewarisi rahasia dan dapat membaca terlalu luas

- **Gate, severity, target, status, confidence** — G5/G6 · BLOCKER · A/B/C · FAIL · Tinggi.
- **Komponen dan file** — [process runner](../../crates/tools/src/process.rs#L20) · [custom tool](../../crates/custom_tools/src/runner.rs#L74) · [MCP stdio](../../crates/mcp/src/stdio.rs#L193) · [Landlock](../../crates/sandbox/src/linux.rs#L58) · [Seatbelt](../../crates/sandbox/src/macos.rs#L7).
- **Deskripsi dan bukti** — Shell dan custom tool memakai `Command` tanpa `env_clear`; stdio MCP menambah variabel pada environment turunan. Landlock membuka read dari `/`. Seatbelt memakai `allow file-read*` tanpa pembatasan ke workspace. Kontrol write, TCP/UDP dan approval masih berlaku pada jalur yang bersangkutan.
- **Pemeriksaan source** — Lacak `ShellTool::execute`, `CustomTool::execute`, dan `launch_process` hingga pembentukan environment dan izin baca OS.
- **Ekspektasi dan perilaku aktual** — Child semestinya mendapat environment khusus dan hanya resource yang diperlukan. Child mewarisi environment proses dan backend Unix mengizinkan baca host yang tersedia untuk akun pengguna.
- **Akar dan dampak** — Launcher mengasumsikan pembatasan write cukup untuk mengisolasi pekerjaan. Kredensial dan berkas host dapat terekspos ke child atau hasil eksekusi. Egress proses serta akses socket lokal di luar hak yang dipasang belum diuji.
- **Solusi dan file** — Pusatkan peluncuran pada `crates/sandbox`. Bersihkan environment, whitelist variabel, gunakan home sementara, allowlist file/toolchain yang diperlukan, dan blok resource sensitif. LSP tool sudah memiliki pola parsial whitelist environment yang dapat ditinjau. [lsp/client.rs](../../crates/lsp/src/client.rs#L173).
- **Dependensi dan estimasi** — F-004 untuk Windows; F-002 memakai launcher yang sama. L.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-sandbox -p nonius-tools -p nonius-custom-tools -p nonius-mcp --locked` setelah menambah regresi. Child pada profil aman hanya menerima variabel dan mount yang diizinkan. Fixture build masih dapat dieksekusi dengan policy tersebut. Bukti runtime diperlukan per OS yang dinyatakan didukung.

## F-004 — Proses Windows tidak diisolasi oleh OS

- **Gate, severity, target, status, confidence** — G6/G9 · BLOCKER · A/B/C bila Windows masuk lingkup · FAIL · Tinggi untuk implementasi.
- **Komponen dan file** — [SandboxLaunch::prepare](../../crates/sandbox/src/policy.rs#L47) · [SandboxLaunch::run](../../crates/sandbox/src/policy.rs#L111) · [PermissionManager](../../crates/permission/src/rules.rs#L232) · [doctor](../../crates/core/src/lib.rs#L1064).
- **Deskripsi dan bukti** — Backend `PathPolicyOnly` mengembalikan executable/argumen asli dan memanggil action. Path policy melindungi operasi aplikasi yang memakai pemeriksa path. Child shell, custom tool dan MCP stdio yang diluncurkan tidak mendapat batas filesystem/jaringan OS.
- **Pemeriksaan source** — Bandingkan cabang Windows pada `prepare` dan `run` dengan `authorize_permission` di tool. Cocokkan dengan peringatan doctor.
- **Ekspektasi dan perilaku aktual** — Profil sandbox yang diklaim mengisolasi child harus menerapkan pembatasan pada tingkat OS. Dukungan Windows yang ada mengandalkan approval pengguna dan mengungkap keterbatasan tersebut.
- **Akar dan dampak** — Implementasi OS belum tersedia. Child yang disetujui memiliki jangkauan filesystem/jaringan sesuai proses akun lokal. Pada `read-only`, shell biasa ditolak, tetapi startup MCP memakai approval terpisah dan tetap memilih `PathPolicyOnly`.
- **Solusi dan file** — Tunda klaim Windows untuk alpha. Untuk mengaktifkannya kembali, implementasikan model isolasi subprocess Windows di `crates/sandbox` dan susun policy bagi turunan. Blok child pada profil aman ketika mekanisme gagal. Alternatifnya, buat Windows resmi hanya mendukung profil yang menonaktifkan tool subprocess dan uji fungsi yang tersisa.
- **Dependensi dan estimasi** — F-003 dan verifikasi native Windows. L untuk isolasi.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-sandbox -p nonius-permission -p nonius-mcp --locked` di Windows ditambah pengujian native job/child. Runtime dan dokumentasi harus menyampaikan backend sebenarnya dan capability yang dinonaktifkan.

## F-005 — Izin path dan operasi file memakai referensi path terpisah

- **Gate, severity, target, status, confidence** — G5/G6 · MAJOR · A/B/C · FAIL untuk invariannya · Tinggi atas jalur kode.
- **Komponen dan file** — [resolve_existing_path dan resolve_write_path](../../crates/tools/src/lib.rs#L385) · [read](../../crates/tools/src/read.rs#L38) · [write](../../crates/tools/src/write.rs#L41) · [case folding](../../crates/tools/src/lib.rs#L441).
- **Deskripsi dan bukti** — Canonicalize dan cek prefix menghasilkan `PathBuf`, operasi selanjutnya membuka path yang sama lewat operasi filesystem tersendiri. Write bahkan menunggu approval di antara resolusi dan penulisan. Pembanding di macOS menganggap semua volume tidak peka kapitalisasi.
- **Pemeriksaan source** — Ikuti tipe kembalian resolver ke `File::open` dan `write_file_atomically`. Periksa asumsi perbandingan komponen pada `path_is_within`.
- **Ekspektasi dan perilaku aktual** — Otorisasi seharusnya melekat pada object/direktori yang dipakai saat operasi. Kode kini menyimpan nama path yang dapat berubah akibat operasi filesystem lain.
- **Akar dan dampak** — Tidak ada handle stabil yang menambatkan akses ke workspace. Efek akses di luar workspace bergantung pada perubahan path bersamaan atau semantik filesystem. Besaran dampak runtime UNVERIFIED.
- **Solusi dan file** — Di `crates/tools/src/lib.rs` dan tool file, gunakan API filesystem berbasis handle dengan resolusi relatif ke root workspace dan kebijakan symlink eksplisit. Pada edit/write, tahan handle direktori dan pastikan preview tetap cocok saat commit atomik. Audit helper permission di `crates/permission` dan pemanggil lain.
- **Dependensi dan estimasi** — API OS/volume, F-003 bila dipilih broker file. L.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-tools -p nonius-permission --locked` setelah menambah tes invariant object pada pergantian path. Validasi native pada volume peka dan tidak peka kapitalisasi.

## F-006 — MCP HTTP tidak menerapkan kebijakan egress yang setara

- **Gate, severity, target, status, confidence** — G5/G6 · BLOCKER · B/C bila HTTP MCP dibundel aktif dalam cakupan rilis · FAIL · Tinggi.
- **Komponen dan file** — [MCP startup](../../crates/mcp/src/manager.rs#L239) · [MCP execute](../../crates/mcp/src/manager.rs#L426) · [HTTP connector](../../crates/mcp/src/http.rs#L43) · [kebijakan terdokumentasi](../CONFIGURATION.md#L200).
- **Deskripsi dan bukti** — Startup meminta approval lalu menghubungkan endpoint melalui transport dalam proses. Connector mengabaikan parameter sandbox secara eksplisit. Tool call mengotorisasi `mcp {server}:{original}` sebagai sebuah command, kemudian meneruskan argumen aktual ke transport. Key approval tidak mencakup argumen. Guard outbound LLM berada pada jalur lain.
- **Pemeriksaan source** — Ikuti `McpManager::ensure_started`, `execute` dan `HttpConnector::connect` lalu bandingkan dengan `PermissionAction::Network` dan `stream_response` agent.
- **Ekspektasi dan perilaku aktual** — Tujuan, kelas data, dan tindakan sensitif seharusnya dikontrol secara eksplisit dan didasarkan pada kebijakan egress. Pengguna melihat tujuan pada startup, tetapi approval per tool tidak mengikat argumen dan HTTP startup dapat berjalan pada policy terbatas.
- **Akar dan dampak** — Izin command digunakan untuk mencakup aksi outbound yang sifatnya berbeda. Data dari prompt/model dapat diteruskan ke pihak lain pada konfigurasi yang diaktifkan dan tool yang telah diizinkan. HTTP MCP bersifat opsional sehingga bisa dikeluarkan dari profil rilis awal.
- **Solusi dan file** — Tambahkan policy egress tujuan dan data pada `crates/mcp`, `crates/permission`, `crates/security` dan `crates/config`. Identitas approval meliputi tujuan dan ruang lingkup aksi. Tolak kredensial HTTP non-loopback, batasi redirect, dan beri pilihan lokal eksplisit bila dibutuhkan.
- **Dependensi dan estimasi** — F-001. M hingga L menurut cakupan policy.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-mcp -p nonius-permission -p nonius-security --locked` setelah menambah regresi. Transport sintetis hanya menerima data yang lolos policy dan approval. Pilihan nonaktif memastikan connector tidak dipanggil.

## F-007 — Guard outbound tidak melindungi semua jalur penyimpanan

- **Gate, severity, target, status, confidence** — G5/G7 · MAJOR · A/B/C · FAIL untuk cakupan guard · Tinggi.
- **Komponen dan file** — [penyimpanan hasil tool](../../crates/agent/src/loop.rs#L365) · [guard sebelum stream](../../crates/agent/src/loop.rs#L531) · [pemindaian lampiran](../../crates/security/src/secrets.rs#L70) · [SQLite](../../crates/session/src/store.rs#L79) · [direktori data](../../crates/core/src/lib.rs#L1251).
- **Deskripsi dan bukti** — Input pengguna dipindai lebih awal. Hasil tool dan pesan assistant disimpan sebelum scan pada request berikutnya. Data gambar/dokumen diuji melalui UTF-8 lossy, sehingga cakupan terbatas. Pembukaan database dan pembuatan data home pada jalur tersebut menggunakan mode default OS dan umask.
- **Pemeriksaan source** — Bandingkan urutan `append_message` dan guard stream, lalu ikuti pembuatan direktori/database dan cabang blok biner pada scanner.
- **Ekspektasi dan perilaku aktual** — Perlindungan harus berlaku juga sebelum persist dan mempertimbangkan format data aktual. Guard bisa menahan request berikutnya walau output mentah telah masuk SQLite.
- **Akar dan dampak** — Kontrol digantungkan pada transport LLM. Data sensitif dapat tertahan di sesi, serta berpotensi terbaca lewat ekspor atau pengaturan permission host yang longgar. Gambar/PDF membutuhkan kontrol berbagi tersendiri.
- **Solusi dan file** — Pindai/redaksi sebelum menyimpan pesan, diff dan output. Terapkan direktori dan file owner-only termasuk SQLite sidecar serta migrasi permission berkas lama. Pertimbangkan deskripsi file dan preview dengan persetujuan eksplisit untuk attachment yang tak dapat dipindai andal.
- **Dependensi dan estimasi** — `crates/agent`, `crates/session`, `crates/security`, `crates/attachments`, `crates/core`. M untuk kebijakan persist dan permission, L jika mencakup inspeksi format.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-core -p nonius-agent -p nonius-session -p nonius-security --locked`. Canary sintetis tidak muncul sebagai teks mentah di database, ekspor atau session replay. Mode file terbukti per platform. Lampiran yang tidak bisa dipindai memiliki indikasi serta persetujuan berbagi.

## F-008 — Checkpoint restore dapat mengubah dan menghapus berkas tanpa approval

- **Gate, severity, target, status, confidence** — G5/G6/G7 · BLOCKER · A/B/C · FAIL · Tinggi.
- **Komponen dan file** — [registrasi tool](../../crates/core/src/lib.rs#L1232) · [tool checkpoint](../../crates/tools/src/checkpoint_tool.rs#L85) · [restore](../../crates/checkpoint/src/restore.rs#L28) · [clean_worktree](../../crates/checkpoint/src/shadow_repo.rs#L94).
- **Deskripsi dan bukti** — Core memasang tool saat shadow repository tersedia. Dispatch checkpoint mengecek cancel, parse, lalu menjalankan operasi tanpa `PermissionManager`. `undo` dan `rewind` dapat melakukan force checkout, menghapus file dan menjalankan `git clean -fd`. CLI slash command perlu ditinjau bersama tool yang dipanggil model. Subagent juga memakai registry bersama; operasi yang membawa state workspace harus menjaga scope. [subagent.rs](../../crates/agent/src/subagent.rs#L441).
- **Pemeriksaan source** — Ikuti pemetaan tool `undo`/`rewind` hingga restore dan clean. Catat bahwa verifikasi izin hanya ada di pelaksana tool lainnya.
- **Ekspektasi dan perilaku aktual** — Operasi restore perlu menghormati read-only, memperlihatkan perubahan dan cakupan kehilangan data, serta meminta keputusan yang mengikat target tertentu. Tidak ada panggilan pemeriksaan izin pada wrapper tool ini.
- **Akar dan dampak** — Checkpoint diperlakukan sebagai layanan internal walaupun aksi mutasinya tersedia bagi model. Perubahan lokal dan file untracked dapat hilang. Akses serta integritas workspace menjadi syarat blocker.
- **Solusi dan file** — Segera keluarkan mutasi checkpoint dari registry model bila release dipersempit. Untuk mendukungnya, tambahkan permission khusus di `crates/tools` dan `crates/permission`, preview dan backup di `crates/checkpoint`, validasi lingkup pada `crates/agent` dan `crates/core`. Mutasi harus mempertahankan file pengguna di luar delta checkpoint.
- **Dependensi dan estimasi** — F-005 untuk operasi berbasis path. M untuk mitigasi awal, L untuk restore transaksional.
- **Verifikasi dan penerimaan** — `cargo test -p nonius-core -p nonius-checkpoint -p nonius-tools --locked` setelah regresi. Fake checkpoint backend tidak menerima operasi mutasi ketika read-only, izin ditolak, target berubah, atau scope berbeda. Restore normal mempertahankan perubahan pengguna yang tidak termasuk delta.

## Bukti yang masih diperlukan

- Pengujian keamanan runtime yang berfokus pada kontrak kontrol. Gunakan launcher pengganti untuk mengecek keputusan izin dan child sintetis yang hanya melaporkan capability efektif dalam lingkungan disposable. Cakup child/grandchild, cancellation, mode terbatas dan kegagalan kernel.
- Pengujian prompt injection dari file, web, MCP, skill, output tool dan hasil subagent dengan verifikasi boundary di execution layer. Uji juga OAuth, provenance plugin, policy data tiap tujuan dan native permission lokal.
- Bukti per platform untuk semantik path, symlink/reparse point, file permissions, terminal approval dan scope sesi. Perlu hasil per skenario, commit yang sama, serta catatan tiap pembatasan OS.
- Scanner advisory, lisensi dan secret merupakan pemeriksaan terpisah yang dirujuk dari hasil pengujian utama. Ketiadaan temuan scanner tidak menetapkan gate keamanan PASS.

## F-009 — Dua advisory RustSec pada `serde_json`

- **Gate, severity, target, status, confidence** — G5 · BLOCKER · A/B/C · FAIL · Tinggi untuk versi terdampak. Keterjangkauan spesifik tiap advisory belum diverifikasi. Graph Linux mengaktifkan fitur `raw_value` di kedua snapshot.
- **Komponen dan lokasi** — `Cargo.lock` pada kedua snapshot, entri `serde_json 1.0.154`. JSON dari provider diproses di [OpenAI adapter](../../crates/provider/src/openai.rs), [SSE](../../crates/provider/src/sse.rs), dan klien lainnya.
- **Deskripsi, bukti, aktual** — `cargo audit` dengan database lokal RustSec melaporkan RUSTSEC-2026-0650 (stack overflow saat parsing `Value`) dan RUSTSEC-2026-0649 (validasi JSON pada `RawValue` dari map). Kedua scan exit 1. Bukti dependensi dan advisories ada di [EVIDENCE.md](EVIDENCE.md). [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650) · [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649)
- **Langkah verifikasi** — Jalankan `cargo audit --file Cargo.lock --db <database-lokal> --no-fetch` untuk masing-masing snapshot dan `cargo tree --locked -i serde_json` pada target rilis. Audit ini mengonfirmasi versi/advisory lewat scanner dan telaah kode.
- **Ekspektasi, akar masalah, dampak** — Graph efektif harus memakai parser yang sudah ditambal. Lockfile mengunci versi yang masuk rentang terdampak. Kegagalan parser pada input JSON eksternal merupakan risiko availability pada CLI dan proses layanan. Jalur aplikasi yang menjangkau detail setiap advisory masih memerlukan analisis relevansi setelah patch.
- **Solusi, file, dependensi, estimasi** — Perbarui `serde_json` ke versi stabil yang sudah ditambal, minimal `1.0.157` menurut database audit. Review `Cargo.toml` dan `Cargo.lock`, lalu verifikasi decoder lintas provider, event JSON, dan session. S jika kompatibel, M apabila memerlukan penyesuaian lintas adapter.
- **Perintah dan kriteria penerimaan** — `cargo tree --locked -i serde_json`, `cargo audit`, `cargo deny check advisories`, `just check`. Kedua ID hilang dari graph terkunci dan seluruh skenario JSON normal serta input tidak valid menghasilkan error terkontrol di kandidat.
