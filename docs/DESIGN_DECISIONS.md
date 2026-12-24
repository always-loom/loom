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
14. **Satu direktori data `~/.nonius` di semua OS** (override `NONIUS_HOME`; Windows `%USERPROFILE%\.nonius`). Alasan: sederhana
    dan konsisten di dokumentasi. Alternatif ditolak: XDG / `~/Library/Application Support` / `%APPDATA%` (lebih sesuai
    konvensi OS tetapi menambah cabang kode dan kebingungan dokumentasi). Bisa diubah bila pemilik menginginkannya.
15. **Crate `platform` untuk kode spesifik OS yang bisa diuji di Linux**: fungsi murni dengan `Os`/`PathStyle`/`ShellKind`/env/jam
    sebagai parameter. Alasan: pemilik hanya punya Linux; logika Windows/macOS harus tetap bisa dites.
16. **Paste lewat tiga jalur** (bracketed paste, paste-burst, `Ctrl+V` baca clipboard). Alasan: crossterm tidak mengirim
    `Event::Paste` di Windows, terminal sering mengambil tombol paste sendiri, dan paste terminal hanya membawa teks.
    Periksa ulang changelog crossterm; bila Windows sudah didukung, jalur burst tetap dipertahankan sebagai fallback.
17. **Seleksi mouse digambar TUI sendiri; OSC 52 hanya untuk terminal di allowlist.** Alasan: mouse capture mematikan seleksi
    native; VTE (GNOME/XFCE Terminal) tidak mendukung OSC 52 dan bisa mencetak sekuensnya.
18. **Sandbox Windows memakai AppContainer** untuk `read-only` dan `workspace-write`; shell tetap meminta approval.
    Launcher memerlukan AppContainer tanpa kapabilitas jaringan. Bila backend gagal, perintah berhenti dan `/doctor` melaporkan hasil probe.
19. **Gambar masuk lewat clipboard native / `Alt+V` / `/paste-image` / `@path`**, bukan lewat paste terminal (hanya teks).
20. **CI native 3 OS adalah bukti perilaku; `just platforms` hanya cek kompilasi.** Agent dilarang mengklaim "teruji di macOS/Windows"
    bila hanya dijalankan di Linux.
21. **5 Des 2026 — Provider memakai kontrak stream netral di `protocol`; adapter menerjemahkan format vendor.** Retry hanya mengulang
    pembukaan request sampai respons HTTP diterima. Setelah delta mulai dikirim, error diteruskan tanpa membuka ulang stream
    agar output parsial tidak terduplikasi. Parser SSE membatasi ukuran baris dan event.
22. **5 Des 2026 — Provider HTTP memakai reqwest dengan rustls.** `aws-lc-sys` memerlukan toolchain C untuk target asing, sehingga
    `nonius-provider` dikecualikan dari cross-check cepat; build dan tes provider tetap dicakup oleh CI native per OS.
23. **5 Des 2026 — Konfigurasi menggabungkan global → proyek → `.env` → environment proses tanpa memutasi environment proses.**
    Ini mempertahankan prioritas environment yang mudah diprediksi sekaligus membuat pemuatan deterministik untuk tes. API key
    hanya dirujuk lewat nama variabel `api_key_env`, dan tampilan Debug meredaksi nilai; alternatif menulis secret langsung di
    TOML ditolak.
24. **5 Des 2026 — Migrasi konfigurasi versi 0 ke versi 1 menambahkan versi saat file dibaca, sedangkan harga model dipetakan
    ke `Catalog` dari crate `models`.** `config` berada di lapisan fondasi dan tidak bergantung ke `models`; arah dependensi ini
    menjaga batas arsitektur. Konfigurasi versi lebih baru ditolak agar tidak diam-diam kehilangan opsi.
25. **5 Des 2026 — Shell tool terkunci kecuali pemanggil memberikan izin eksplisit; pembatalan/timeout menghentikan process group
    atau Windows Job Object melalui `command-group`.** Batas izin terlihat pada kontrak tool; sandbox OS diterapkan oleh
    `nonius-sandbox`, sementara peminta approval runtime dihubungkan oleh agent loop.
26. **5 Des 2026 — Permission manager bergantung pada `protocol::Approval`, bukan `runtime`; approval sekali pakai dikonsumsi
    oleh request tool yang cocok, sedangkan approval sesi dibatasi pada tool, aksi, dan resource yang sama.** Agent loop roadmap 1.7
    menjadi penghubung dengan `ApprovalBroker`, menjaga arah dependensi.
27. **5 Des 2026 — Landlock dijalankan pada thread launcher khusus, bukan thread aplikasi; ABI 1–3 ditolak secara default
    (opt-in `NONIUS_ALLOW_LANDLOCK_NO_NETWORK=1`), ABI 4–9 menegakkan filesystem + TCP saja (UDP tidak dibatasi), dan ABI 10+
    menegakkan filesystem + TCP/UDP.** Landlock melekat pada thread serta turunannya,
    sehingga membatasi worker thread aplikasi dapat membatasi proses Nonius sendiri. macOS memakai profil Seatbelt melalui
    `sandbox-exec` deprecated. Implementasi Windows dijelaskan pada keputusan AppContainer.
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
32. **5 Des 2026 — TUI memakai Ratatui 0.30.2 + Crossterm 0.29 dan renderer Markdown subset internal.** Crossterm menangani
    abstraksi terminal lintas OS; pemrosesan sesi tetap melalui `Core` dan kontrak `Op`/`Event`. Input satu baris dan approval
    minimal dibutuhkan agar turn dapat dijalankan pada 2.1; editor multiline dan paste ditunda ke 2.2/2.3. MSRV workspace
    dinaikkan ke Rust 1.88 sesuai kebutuhan Ratatui; native CI 3 OS tetap menjadi verifikasi yang belum terpenuhi.
33. **6 Des 2026 — Input TUI memakai Enter untuk baris baru dan Ctrl+Enter untuk submit; parsing tetap di crate.**
    Editor dan riwayat berada di TUI; klasifikasi slash command/`!cmd` ada di `commands`, sedangkan pemicu dan format mention
    serta indeks file yang menghormati `.gitignore` ada di `workspace` dan diekspos melalui fasad Core. Perintah `!cmd`
    dikirim sebagai permintaan shell ke agent agar approval dan sandbox tetap berlaku; frontend tidak menjalankan proses
    secara langsung. Built-in `/help`, `/clear`, dan `/exit` tetap lokal.
34. **6 Des 2026 — Lampiran memakai `Attachment::{Document,Text}` dan `ContentBlock::Document`, bukan hanya catatan teks.**
    `attachments` mengekstrak teks PDF/Word/Excel/CSV dan meresize gambar; core memilih PDF inline saat model dan provider
    sama-sama mendukung, selain itu memakai teks ekstraksi. Mention file teks/kode tidak dijadikan lampiran agar isi file tidak
    menggandakan konteks; agent membacanya lewat tool. Adapter OpenAI-compatible menolak `Document` secara eksplisit karena API
    chat completions tidak menerima dokumen inline.
35. **6 Des 2026 — Diff approval dihitung di tool pemodifikasi, bukan di TUI atau `ApprovalBroker`.** Hanya `write`, `edit`, dan
    `apply_patch` yang memiliki isi sebelum/sesudah; diff diteruskan sebagai parameter opsional `ToolApprovalHandler` dan
    `Event::ApprovalRequested`, lalu dirender TUI dengan gaya baris tanpa mengubah kontrak `PermissionRequest`. Picker model/sesi
    dan resume adalah fitur sesi TUI: resume memuat ulang runner dengan model tercatat dan memuat riwayat dari SQLite;
    picker model tidak menulis konfigurasi global.
36. **6 Des 2026 — MCP memakai crate `rmcp` (3.12.1), bukan implementasi JSON-RPC sendiri.** Protokol dan transport
    stdio mengikuti implementasi resmi; feature produksi hanya `client` + `transport-async-rw`, sedangkan `server`
    dipakai untuk server in-memory pada tes. Ini menghindari memelihara parser/state machine protokol sendiri.
37. **6 Des 2026 — Server MCP dijalankan lazy dan tanpa retry otomatis.** Start hanya terjadi pada mode Build saat turn
    membutuhkan tool; setiap server meminta approval sekali (command, args, cwd, backend sandbox, nama kunci `env`).
    Penolakan/kegagalan disimpan sebagai status akhir selama proses hidup, dan server yang berhenti membuat tool-nya
    ditarik tanpa restart. Mode Plan tidak pernah menjalankan server. Alternatif start-eager ditolak karena menjalankan
    proses pihak ketiga tanpa kebutuhan nyata.
38. **6 Des 2026 — Nama tool MCP adalah `mcp__<server>__<tool>` dengan sanitasi dan batas 64 karakter.** Bila melebihi
    batas, nama dipotong dan diberi hash FNV-1a deterministik; kolisi antar-server diberi suffix `__2`, `__3`, dst.
    Nama pendek dan stabil penting untuk kompatibilitas provider, sedangkan hash deterministik menjaga hasil sama antar
    proses. Nama tool registry lokal menang bila bertabrakan dengan nama MCP.
39. **6 Des 2026 — Server MCP dijalankan di bawah sandbox yang sama dengan tool shell dan seluruh pohon prosesnya
    dihentikan saat batal/timeout.** Command diselesaikan lewat `platform::exec` (PATHEXT di Windows) dan proses
    dijalankan sebagai process group (Unix) atau Job Object (Windows) via `command-group`; stderr dibatasi 8 KiB untuk
    pesan kegagalan. `workspace-write` menolak jaringan, sehingga server berbasis `npx -y` memerlukan `policy = "full"`.
40. **6 Des 2026 — 3.1 dipecah menjadi 3.1a/b/c.** 3.1a mencakup stdio, manager, approval, dan integrasi tool;
    3.1b menambahkan Streamable HTTP untuk server remote; 3.1c menambahkan OAuth interaktif. Pemecahan ini menjaga
    tiap iterasi dapat diuji dan tidak mencampur transport jaringan dengan siklus hidup proses lokal.
41. **6 Des 2026 — Transport MCP Streamable HTTP memakai rmcp + reqwest dan token hanya berasal dari environment.**
    `[mcp.servers.<nama>]` menerima `url`, `headers`, dan `bearer_token_env`; `command` dan `url` saling eksklusif.
    Token di-resolve saat load dari `.env` + environment proses (pola `ProviderConfig::api_key`), tidak bisa diisi
    TOML, dan Debug/approval/doctor hanya menampilkan nama variabel serta kunci header. Query URL diredaksi;
    `http://` non-loopback dengan secret menjadi Warning doctor, bukan error load. OAuth interaktif ditunda ke 3.1c,
    sementara 401/403 dilaporkan sebagai pesan autentikasi yang jelas. Client HTTP berjalan di dalam proses Nonius,
    sehingga sandbox subprocess tidak berlaku; approval menampilkannya sebagai "not applicable".

42. **6 Des 2026 — OAuth MCP memakai alur eksplisit, file 0600, DCR + PKCE, dan binding URL/issuer.**
    Hanya `nonius mcp login <server>` yang membuka browser; agent loop tidak pernah membuka browser atau
    menunggu OAuth di tengah turn. Kredensial disimpan per server di `<NONIUS_HOME>/mcp-oauth` sebagai
    file JSON atomik 0600 (direktori 0700 Unix), terikat pada URL server dan issuer OAuth yang
    menerbitkan token; `rmcp` membuang kredensial bila issuer berubah dan refresh bersamaan
    diserialkan dengan lock `fs4`. Transport HTTP memakai `AuthClient` hanya bila kredensial ada dan
    issuer cocok; tanpa kredensial perilaku 3.1b tidak berubah. OAuth client pra-terdaftar, keyring OS,
    dan login reaktif dari agent loop ditunda/ditolak untuk 3.1c. Token, kode, dan nilai header tidak
    pernah dicetak; `Debug` store meredaksi isinya.

43. **6 Des 2026 — Skills memakai indeks metadata + muat on-demand; proyek menimpa global; skill rusak non-fatal.**
    `SKILL.md` hanya frontmatter subset YAML (`name`, `description`, opsional `disable-model-invocation`)
    dan body. Indeks dibaca saat sesi dibuat; prompt memuat daftar `name`/`description`, sedangkan isi
    dibaca ulang saat tool `skill` memanggil sehingga edit langsung berlaku. Lokasi
    `~/.nonius/skills` + `<workspace>/.nonius/skills`; root akhir menang, skill rusak menjadi warning,
    `disable-model-invocation` menyembunyikan dari model/tool tetapi tetap di CLI. Tanpa plugin/marketplace/
    URL jarak jauh di 3.2; skill proyek dianggap instruksi pengguna dan perlu ditinjau bila dari repo pihak
    ketiga. Tool tidak mengeksekusi isi skill; tool lain tetap lewat permission/sandbox.

44. **6 Des 2026 — Custom tool dari config memakai top-level `[[tools]]`, command argv, dan subset JSON Schema.**
    Definisi `name`/`description`/`command`/`input_schema` di config global/proyek; `input_schema`
    string JSON, semua placeholder wajib ada di `properties`+`required`, dan dukungan schema dibatasi
    supaya keyword tidak dikenal gagal load (tidak diam-diam tidak divalidasi). Command dipecah
    `shlex` lalu disubstitusi setelah split, jadi nilai dari model tidak bisa memutus argumen; eksekusi
    memakai `launch.run(...)` agar Landlock/Seatbelt benar-benar diterapkan, dengan approval, timeout,
    batas output, dan pembatalan yang sama dengan tool shell. Tidak ada plugin/URL/setting per tool di 3.3;
    tool local hanya ditampilkan prompt dan `nonius tools list`.

45. **6 Des 2026 — Checkpoint memakai shadow Git repository bare di luar workspace, bukan `.git` proyek.**
    Lokasi `<NONIUS_HOME>/checkpoints/<fnv1a(canonical workspace)>/repo`; tiap checkpoint adalah commit
    penuh dari snapshot file non-ignored, dan restore dilakukan `git checkout`/`read-tree` ke workspace
    tanpa menjadikannya work tree Git kedua. Alasan: history/status/ignore milik pengguna tidak terkontaminasi,
    checkpoint bisa dibersihkan terpisah, dan kerja di repo yang sudah punya `.git` tetap aman. Alternatif
    memakai `.git` proyek ditolak karena mencampur ref/index pengguna dan tidak bisa dihapus tanpa menyentuh proyek.
    Kunci workspace adalah hash FNV-1a dari path absolut terkanonal; file repo dan data home dikecualikan dari snapshot.

46. **6 Des 2026 — Checkpoint mensyaratkan binary `git` di PATH.** Saat `CheckpointStore::open`, git dijalankan
    untuk menginisialisasi/memeriksa repo; bila tidak ada, checkpoint tidak tersedia, Core tetap berjalan
    (mode tanpa checkpoint), `/doctor` melaporkan Fail, dan tool/command memberi pesan "install git".
    Alternatif memakai `git2`/libgit2 ditolak karena menambah dependensi C/toolchain dan menambah state
    yang harus sinkron secara manual.

47. **6 Des 2026 — Snapshot otomatis terjadi sebelum tool yang mengubah workspace, bukan sesudahnya.**
    Hook `before_tool` yang menandai tool non-read-only memanggil `snapshot("before <tool>")` secara blocking;
    tool read-only (termasuk `checkpoint` sendiri) tidak memicu snapshot. Bila snapshot gagal, tool ditolak
    sebelum dieksekusi (fail-closed) sehingga undo tidak menyesatkan. Snapshot tidak membuat commit saat
    tidak ada perubahan. `save` manual tetap tersedia untuk label eksplisit.

48. **6 Des 2026 — Kebijakan ignore memakai krate `ignore` dengan `.gitignore` workspace, tanpa global/exclude/parent.**
    `hidden(false)`, direktori `.git` (termasuk `.git` bersarang) dan data checkpoint dikecualikan; socket/FIFO/
    device tidak merepresentasikan Git sehingga dilewati; symlink disimpan sebagai link beserta target,
    mode executable dipertahankan, CRLF/BOM dianggap bytes. `.gitignore` sendiri dilacak kecuali diabaikan.
    File yang diabaikan saat snapshot tidak pernah dipulihkan oleh undo/rewind.

49. **6 Des 2026 — Undo/rewind destruktif dan menghapus file yang dibuat setelah checkpoint target.**
    `undo` mengembalikan checkpoint terbaru; `rewind <target>` mengembalikan target (id, prefix, potongan
    pesan, atau indeks 1-based terbaru→terlama). Keduanya melakukan `checkout -f`, menghapus path yang hanya
    ada di checkpoint/head yang lebih baru, lalu `git clean -fd` (tanpa `-x`) untuk menghapus file untracked.
    Data checkpoint dan file yang di-.gitignore tidak dihapus; karena itu file buatan tool yang tidak di-ignore
    ikut terhapus, sementara artefak ignored tetap utuh. Undo/rewind bukan operasi aman untuk file untracked
    pengguna yang tidak di-ignore; dokumentasi harus menyebutkan efek ini.

50. **6 Des 2026 — File yang ada di `.gitignore` tidak dikelola checkpoint.** Kebijakan ini sengaja:
    build output, `node_modules`, `.env`, dan artefak lokal tidak memenuhi shadow repo dan tidak akan
    ter-restore atau ter-bersihkan oleh undo/rewind. Konsekuensinya perubahan file ignored tidak bisa
    dibatalkan; pengguna yang butuh checkpoint untuk file tersebut harus mengeluarkan aturan ignore-nya
    atau menyimpannya di luar ignore. Alternatif memaksa semua file ditolak karena ukuran/rahasia/performa.

51. **6 Des 2026 — Angka pada `/rewind` dan tool `checkpoint rewind` adalah indeks 1-based dari daftar checkpoint
    terbaru→terlama, mencakup semua commit yang tersedia (`--all`), bukan hanya cabang kerja saat ini.**
    Setelah rewind, checkpoint yang lebih baru tetap dapat ditargetkan lagi; referensi numerik di luar rentang
    gagal dengan pesan yang jelas. ID penuh, prefix unik, dan potongan pesan juga diterima; prefix/pesan yang
    ambigu ditolak dan menampilkan kandidat. Alasan: angka mudah dipakai di TUI/CLI dan tidak bergantung pada
    panjang riwayat cabang, sedangkan `--all` mencegah checkpoint tertinggal rapi setelah rewind.

52. **6 Des 2026 — Memori menyimpan catatan yang disetujui pengguna berdasarkan path kanonik workspace.**
    Database `<NONIUS_HOME>/memory.sqlite3` memakai transaksi SQLite untuk mencegah duplikasi dan menjaga
    batas 64 catatan saat beberapa proses menulis bersamaan. Penyimpanan ditolak pada sandbox
    `read-only` dan persetujuan berlaku untuk isi catatan yang ditampilkan. Delapan catatan terbaru
    masuk prompt sesi utama sebagai data latar, melalui pemindai outbound yang sama dengan pesan lain.
    `nonius memory forget` mengeluarkan catatan dari recall, sementara riwayat sesi disimpan terpisah.
    Worktree subagent memiliki path sendiri dan tidak dapat menulis ke memori workspace induk.

53. **6 Des 2026 — Router memilih adapter dari entri model dan memakai ulang adapter per ID provider.**
    Core memakai router yang sama untuk startup, pergantian model, dan resume. Adapter default
    dibuat saat startup untuk melaporkan kesalahan konfigurasi lebih awal. Adapter tambahan dibuat
    saat dipilih, sehingga konfigurasi provider tambahan yang belum siap tidak menghalangi sesi
    default. Jika ID versi memakai metadata dari prefiks yang terdaftar, model request dan metadata
    sesi tetap memakai ID versi. Saat `NONIUS_MODEL` memilih model lain, provider model tersebut
    berlaku kecuali pengguna menetapkan `NONIUS_PROVIDER`, yang harus cocok. TUI memakai kapabilitas
    gabungan model dan adapter dari sesi aktif untuk pratinjau dan persiapan lampiran.

54. **6 Des 2026 — Fallback bersifat opsional dan hanya berlaku sebelum event pertama dari stream.**
    `fallback_models` memberikan urutan model cadangan secara eksplisit. Perpindahan mengikuti
    klasifikasi kegagalan sementara milik retry. Setiap tujuan diperiksa ulang oleh outbound
    guard. Cadangan yang layak menjaga riwayat request dan menyesuaikan batas keluaran berdasarkan
    estimasi konteks. Event pertama, termasuk usage dan fragmen tool call, mengikat request ke
    provider yang merespons agar hasil parsial tidak tercampur. Event protokol
    `ProviderFallback` ditambahkan agar frontend menunjukkan perubahan tujuan tanpa mencampur
    pemberitahuan ke jawaban model. Penggunaan dicatat dengan ID model yang merespons.

55. **6 Des 2026 — Prompt caching diatur per provider dan memakai cache bawaan API.**
    `prompt_cache` bersifat opt-in untuk mempertahankan kompatibilitas endpoint lama.
    Anthropic menerima `cache_control` di level request, sedangkan OpenAI tetap memilih
    cache otomatis dan mengirim statistik bila diminta lewat `stream_options.include_usage`.
    Adapter yang dipilih oleh router atau fallback memakai pengaturan providernya sendiri.
    Statistik kumulatif Anthropic dikonversi menjadi selisih antar-event. Total prompt
    OpenAI dipisah menjadi input biasa, baca cache, dan tulis cache untuk pencatatan biaya.
    [Anthropic Messages](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)
    [Streaming Anthropic](https://platform.claude.com/docs/en/build-with-claude/streaming)
    [Prompt caching OpenAI](https://developers.openai.com/api/docs/guides/prompt-caching)

56. **6 Des 2026 — Audit tool mencatat metadata dan batas biaya memakai cadangan SQLite.**
    Audit menyimpan awal dan hasil tool call agent dengan skema JSONL yang berisi label
    terdaftar serta ID lokal. Argumen, hasil tool, dan ID panggilan buatan provider tidak
    diserialisasi. Percobaan tool berhenti bila audit awal gagal ditulis.
    Anggaran menggunakan migrasi sesi v4 untuk hubungan subagent dan cadangan perkiraan USD.
    Transaksi tulis SQLite menyerialkan pemeriksaan dan pembuatan cadangan agar request
    paralel tidak menggunakan sisa anggaran yang sama. Usage akhir menghapus cadangan
    terkait secara atomik. Cadangan tanpa usage akhir dapat tetap terhitung secara
    konservatif. Histori sebelum v4 tidak mempunyai hubungan sesi induk yang tersimpan.
    Pemindai outbound mencakup skema tool, nilai kredensial yang diketahui, dan teks
    yang dapat terlihat pada byte lampiran. File riwayat sesi tetap terpisah dari audit.

57. **7 Des 2026 — Watcher menginvalidasi indeks dan kredensial OS melengkapi environment.**
    Pencarian memakai aturan ignore standar dan `.noniusignore`. Perubahan watcher ditandai
    secara atomik. Bila backend watcher bermasalah, indeks dipindai pada pencarian berikutnya.
    API key dari environment diprioritaskan atas keyring. Token OAuth Device Authorization
    Grant menyimpan waktu kedaluwarsa pada entri keyring. Tracing ke stderr menyunting seluruh
    event yang cocok dengan pemindai secret.

58. **7 Des 2026 — Transport memakai sesi Core dengan batas sesuai klien.**
    Server menerima prompt teks lewat WebSocket loopback dengan bearer token dan satu giliran
    aktif per koneksi. ACP memakai SDK v1 dan menerima workspace yang sama dengan proses.
    Gateway membatasi pengirim serta channel dan memakai Plan per pesan agar percakapan
    jarak jauh tidak menjalankan tool. Git dan LSP CLI menerima argumen secara langsung.

59. **7 Des 2026 — Tool web memakai izin jaringan yang sudah ada.**
    Fetch menerima nama domain HTTPS, memeriksa seluruh hasil DNS, dan memakai alamat
    yang lolos pemeriksaan untuk koneksi TLS. Pengalihan dan proxy dinonaktifkan.
    Pencarian memakai satu endpoint Brave dengan API key dari environment dan memeriksa
    kueri terhadap inventaris secret Core. Klien HTTP tool web diaktifkan dari Core agar
    pemeriksaan lintas target untuk crate tool dasar tetap dapat dijalankan tanpa backend TLS.

60. **7 Des 2026 — Daftar tugas mengikuti umur runner dan pembaruan CLI bersifat manual.**
    Daftar tugas terpisah per runner, termasuk subagent, dan kosong saat sesi dibuka ulang.
    `nonius update` membandingkan versi binary dengan rilis stabil dan menampilkan tautan
    GitHub saat versi yang lebih baru tersedia.

61. **7 Des 2026 — Web search memilih satu provider dari environment proses.**
    Nonius mempertahankan Brave sebagai default bila key Brave tersedia dan dapat memakai
    Firecrawl dengan key tersendiri. Pemilik proses dapat memilih provider secara eksplisit.
    Kueri hanya dikirim ke satu backend, termasuk saat layanan gagal. Kedua key dicakup
    pemindai secret Core.

62. **10 Des 2026 — Picker `/` dan `@` adalah satu katalog invocable, dan tool dipanggil langsung.**
    `Core::invocables` menggabungkan command kustom, built-in, tool, MCP, dan skill dengan
    precedence custom → built-in → tool → MCP → skill; TUI menambahkan command khusus TUI di
    atasnya tanpa mengubah `Core`. Tool dipanggil lewat `Op::RunTool` sehingga permission,
    sandbox, approval, hook, dan audit tetap berlaku, tanpa meminta model memanggilnya. MCP
    dinyalakan sekali saat picker `/` pertama dibuka (`Op::StartMcp`) agar daftar tool lengkap.
    Skill dapat dipanggil lewat `/nama-skill` atau `@skill:nama`; keduanya mengirim body skill
    sebagai prompt. Hasil tool langsung tidak ditulis ke riwayat percakapan, tetapi tetap masuk
    audit log. Alternatif "model memanggil tool" ditolak karena picker berisi tool yang belum
    tentu dipilih model dan pengguna mengharapkan eksekusi langsung.

63. **10 Des 2026 — Setup provider mendeteksi model lewat endpoint, bukan input manual.**
    Endpoint Custom selalu kompatibel OpenAI; Anthropic/Gemini/Ollama memakai preset. Penulisan config
    memakai `toml_edit` + preflight config gabungan, key hanya di keyring/env, dan `Core` memuat ulang
    router setelah penyimpanan supaya sesi TUI tidak perlu restart. Deteksi TUI berjalan di task terpisah
    agar Esc tetap responsif. Alternatif ditolak: field flavor baru di config (memperluas skema/router
    untuk kasus jarang) dan menulis ulang seluruh TOML (menghapus komentar pengguna).

- **8 Des 2026 — Distribusi binary Nonius.** Rilis memakai satu ZIP atau TAR.GZ
  per target dan satu manifest SHA-256. Installer menyelesaikan versi stabil
  dari manifest, kemudian mengambil arsip dari URL bertag. Draft diuji dengan
  aset yang diambil lewat autentikasi GitHub, dan rilis yang diterbitkan diuji
  lewat URL publik. Website menerima salinan byte dari aset yang sama.

- **8 Des 2026 — Lisensi kode dan installer Nonius.** Keduanya memakai Apache 2.0.
  Setiap paket Cargo mewarisi penetapan lisensi workspace. Arsip binary
  menyertakan berkas `LICENSE` dari root repositori.

- **8 Des 2026 — Enter menjadi pintasan kirim bawaan TUI.** Shift+Enter menambah
  baris. TUI mengaktifkan pelaporan modifier pada terminal yang mendukung
  protokol Kitty dan menerima Alt+Enter sebagai cadangan pada pengaturan bawaan.
  Konfigurasi eksplisit `tui.submit_key` tetap menentukan pintasan kirim.

- **8 Des 2026 — Setup menyertakan contoh pengaturan opsional.** Contoh TOML
  tetap berupa komentar agar nilai bawaan, hook, dan server MCP mengikuti
  konfigurasi aktif. Variabel kosong ditulis ke `.env.example` di proyek.
  Pengguna provider cloud dapat menunda pengisian API key sampai diperlukan.

- **11 Des 2026 — Impor MCP eksternal hanya menerima subset yang Nonius jalankan.**
  `nonius mcp import <path>` menerima root `mcpServers`, stdio (`command`, `args`,
  `env`, `cwd`) atau HTTP (`url`, `headers`), lalu menulis server baru ke
  `nonius.toml`. Nama konflik dan field tak dikenal gagal tanpa menimpa config.
  Nonius tidak mengimpor SSE, OAuth credential, atau opsi khusus klien. Nilai env
  dan header disalin verbatim; pengguna harus meninjau config sebelum commit.
  Bentuk `mcpServers` umum dipakai klien, tetapi bukan format resmi universal MCP.

- **11 Des 2026 — Picker visual tetap tanggung jawab TUI.** Katalog Core mencakup
  `task` karena AgentRunner menambahkannya ke setiap runner build. Server WebSocket,
  ACP, dan gateway tidak diberi picker TUI; klien headless memakai slash input dan
  API yang sesuai protokolnya. Hasil tool yang dipilih langsung tetap hanya dicatat
  pada audit, bukan riwayat percakapan.

- **12 Des 2026 — Pengelolaan lampiran mengikuti draf.** TUI mencantumkan file
  yang masih disebut di draf dan gambar dari clipboard. Menghapus file menghapus
  mention yang merujuk ke file itu. Core memuat file clipboard saat prompt
  dikirim. Agent melewati file eksternal yang ditolak sebelum permintaan
  dikirim ke model dan meneruskan sisa input.

- **12 Des 2026 — Picker direktori memverifikasi tujuan saat dipilih.** Core
  menyediakan metadata direktori kepada picker. `/cd` dan `/dir` membatasi
  penjelajahan ke workspace aktif. `/workspace` dapat menjelajah direktori
  lain. Ketiganya memakai pemeriksaan izin saat pengguna memilih tujuan.

- **11 Des 2026 — Batas instalasi pihak ketiga tetap fail-closed.** Marketplace
  menerima path lokal sampai Nonius dapat memverifikasi sumber Git remote dan pin
  immutable sebelum mengeksekusi hook. MCP OAuth tetap memakai DCR dan file private
  Nonius sampai alur client pra-terdaftar serta keyring lintas OS tersedia. Plugin
  `npx` tetap memerlukan Node/npm/tar; Nonius tidak mengunduh toolchain otomatis.

- **11 Des 2026 — Windows OS sandbox memakai AppContainer, bukan Job Object saja.**
  Target desain: AppContainer membatasi akses filesystem/jaringan; Job Object
  membatasi proses turunan dan pembatalan. `full` tetap tanpa sandbox. Workspace
  tidak boleh diberi ACL SID sandbox secara langsung; isolasi writable harus memakai
  staging privat dan pemindahan hasil yang tervalidasi. Launcher memakai wrapper Rust
  `sandboxrs-windows`, memeriksa backend yang dipilih, dan memberi ACL pada staging.
  Perubahan diterapkan setelah proses berhenti. Konflik dengan isi workspace dan
  reparse point membatalkan penerapan.
# Pertanyaan interaktif TUI

`ask_question` memakai pasangan `Event::QuestionRequested` dan
`Op::QuestionResponse`. Runtime menunggu jawaban melalui broker terpisah dari
approval tool. Pembatalan turn mengakhiri penantian tanpa jawaban. Pemisahan
ini menjaga keputusan izin tool berbeda dari jawaban pertanyaan pengguna.

50. **11 Des 2026 — Model baru mengaktifkan tool secara default.** Metadata discovery provider
    tidak selalu mencerminkan dukungan tool pada route aktual, sehingga tidak boleh otomatis
    menonaktifkannya. Pengguna tetap dapat menulis `supports_tools = false` secara eksplisit.

51. **11 Des 2026 — Progress tool TUI digabung per pemanggilan dan dapat di-expand.** Output tool
    otomatis dikirim sebagai event agar pengguna bisa memeriksa hasilnya tanpa menambahkannya ke
    pesan percakapan model. Label role dan progress memakai gaya muted agar isi chat tetap utama.

52. **12 Des 2026 — TUI memakai warna netral untuk teks, folder hijau, dan file biru bergaris bawah.**
    OpenAI-compatible adapter juga menggabungkan text parts dalam `delta.content`; provider yang
    mengirim bentuk array tidak lagi memutus respons dengan error.

53. **12 Des 2026 — Modal TUI memakai frame dan navigasi pilihan yang konsisten.** Approval
    menampilkan allow once, allow for session, dan deny. Deny menjadi pilihan awal; shortcut
    `y`/`s`/`n` tetap tersedia, Escape menolak, dan Page Up/Down menggulir diff.

54. **12 Des 2026 — File eksternal dan perpindahan workspace perlu verifikasi.** TUI
    menggunakan dialog approval dengan pilihan izin sekali, trust persisten, dan tolak.
    Trust baca berlaku untuk satu file kanonis dari workspace asal. Trust navigasi berlaku
    untuk direktori tujuan yang dipilih. Kedua izin dicatat terpisah di direktori data Nonius.
    Agent menyiapkan lampiran eksternal setelah izin. Jalur pembacaan memakai broker yang
    sama, dan shell serta tool tulis tetap mengikuti kebijakan sandbox.

# Mode keputusan sesi TUI

`/permissions` mengubah pilihan dalam sesi aktif. Agent tetap mengevaluasi kebijakan
izin sebelum menyetujui edit otomatis. Pertanyaan yang dilewati memberi tahu model
untuk memilih sendiri. Mode ini tidak menyimpan jawaban atau izin atas nama pengguna.
Runtime dan frontend tetap menggunakan kontrak approval yang sama.

- **13 Des 2026 — Pilihan hunk terikat pada satu izin.** Tool membentuk diff dari konten yang
  akan diubah, mencocokkan indeks dari dialog, dan memeriksa isi file lagi sebelum menulis.
  Pilihan hunk berlaku sekali. Dialog utama tetap menyediakan persetujuan perubahan penuh.
- **13 Des 2026 — Fork dan impor membuat sesi lokal baru.** Penyimpanan riwayat memakai transaksi
  SQLite. Impor memakai workspace aktif dan model bawaan saat model sumber tidak tersedia.
  Data pemakaian, checkpoint, dan izin dari sesi sumber tetap terpisah. Saat mengimpor, pesan
  berperan sistem diperlakukan sebagai riwayat pengguna.

- **13 Des 2026 — Meter memakai estimasi sebelum kirim.** Meter menghitung riwayat, draf,
  ekspansi skill, dan perkiraan dari metadata lampiran. File eksternal tetap menunggu izin.
- **13 Des 2026 — Pencarian simbol menerima root Git eksplisit.** Pencocokan identifier
  dilakukan lokal di file sumber dengan aturan ignore. Hasil menunjuk lokasi dan jenis kecocokan.

# 2026-12-12 — Terminal persisten dan preset MCP

- Terminal persisten berjalan sebagai child process dari tool native Nonius. Start dan input perlu approval shell, sesi memakai launcher sandbox yang sama, terikat ke workspace asal, dan dibatasi delapan proses.
- Browser memakai Microsoft Playwright MCP pada commit `a01a6ab31664b05cae989d2037fa3aa373002f46`; media memakai remote ElevenLabs MCP dengan OAuth.
- Preset MCP hanya mengubah config. Server tetap meminta approval saat pertama dijalankan. Media dapat mengonsumsi kredit akun.
- Desktop belum diaktifkan. Kontrol GUI butuh akses layar dan input OS yang tidak cocok dengan sandbox workspace saat ini; perlu desain sandbox terbatas khusus desktop.

- **13 Des 2026 — Tes MCP memakai koneksi terpisah.** Startup satu kali melewati connector dan
  sandbox yang sama. Hasil menampilkan metode autentikasi dan nama tool. OAuth public client
  terdaftar menyimpan kredensial di keyring OS dan mendukung callback loopback pada port terdaftar.
- **13 Des 2026 — Frontend menjawab pertanyaan pada giliran aktif.** ACP memakai form jika
  koneksi mengiklankan dukungan. Gateway menerima jawaban dengan ID pertanyaan dari channel
  dan pengguna yang masuk allowlist. Sesi gateway hanya menawarkan tool klarifikasi.

### Progres subagent dan marketplace Git

- Event progres membawa ID tugas, deskripsi pendek, serta status atau nama tool. TUI memperbarui
  satu baris per tugas. Argumen, output tool, dan teks model anak tetap di sesi anak.
- Pratinjau marketplace mengambil `marketplace.json` sebagai blob Git pada commit yang dipin.
  Katalog disimpan setelah persetujuan. Instalasi memeriksa pin plugin dan identitas manifest
  sebelum mengganti plugin lokal.

### Provider custom dan ID model lokal

- TUI menyimpan pilihan model hasil discovery dalam satu pembaruan config, sehingga kegagalan validasi tidak meninggalkan sebagian pilihan.
- ID model yang sama pada dua provider memakai `provider::model` sebagai ID lokal untuk provider kedua. Router dan sesi memakai ID lokal; request API melepas prefiks provider. Pemilihan model pada TUI menampilkan provider agar pengguna dapat membedakan rute.
- Nama provider custom dibatasi huruf ASCII, angka, `-`, dan `_`, sesuai validasi setup provider dan agar nama tabel TOML mudah dibaca.
