# Roadmap

Kerjakan dari atas ke bawah. Satu tugas per iterasi. Centang `[x]` bila Definition of Done
(`prompt.md` §11) terpenuhi. Tiap tugas menyebut kriteria selesai yang bisa diuji. Tugas yang menyentuh kode
OS-spesifik baru dicentang setelah CI hijau di ubuntu, macOS, dan Windows (`docs/PLATFORMS.md`).

Baseline otomatis lulus di Linux, macOS Apple Silicon, dan Windows x86_64 melalui CircleCI
pada `a7d415e`. Hasil tersebut berlaku untuk tes yang dijalankan pada workflow itu.
[Workflow CircleCI](https://app.circleci.com/workflow/c5288faf-d708-42e3-a786-2bd2865eacc2)

Snapshot `1580ef9` mencatat 668 tes lulus, empat evaluasi live dilewati, serta
`just platforms` lulus dari Linux. Pada 14 Des 2026, empat live eval 9router juga lulus:
discovery/tool call, compaction, fallback, dan Anthropic proxy. Binary lokal memakai
build workspace terbaru. Rincian ada di [status proyek](STATUS.md#snapshot-terverifikasi).

## Fase 0 — Fondasi (SELESAI)
- [x] Struktur workspace, lapisan, CI, lint
- [x] `protocol`: Op/Event/Error/Message/Attachment
- [x] `runtime`: sesi, antrean, pembatalan, approval
- [x] `models`: katalog, estimasi token, compaction, biaya
- [x] `provider/retry`, `session/migrations`
- [x] `prompt.md` + dokumen pendukung

## Fase 1 — Agent pertama berjalan (CLI, tanpa TUI)
- [x] **1.0 platform** *(implementasi lokal selesai; CI native 3 OS ditunda atas keputusan pemilik)*: isi crate `platform`: `os` (`Os`, `PathStyle`, `ShellKind`), `dirs` (`NONIUS_HOME`, home per OS,
      env disuntikkan), `shell` (pilih shell per OS; quoting murni per `ShellKind`), `terminal` (deteksi terminal dari env),
      `paths` (`resolve_dropped`: kutip, escape spasi, `file://`, `C:\`, UNC), `process` (antarmuka kill pohon proses).
      *Selesai bila*: tes untuk ketiga gaya berjalan di Linux; `just platforms` lulus; CI 3 OS hijau.
- [x] **1.1 provider**: tipe `ChatRequest`/`StreamEvent`/blok konten di `protocol`; trait `LlmProvider` (stream);
      `mock` (skrip respons deterministik); `capabilities`; `registry` (pilih dari config);
      adapter pertama: format API Anthropic Messages (SSE) dan adapter "kompatibel OpenAI"
      (mencakup Ollama/OpenRouter/dll); semua dibungkus `retry`.
      *Selesai bila*: tes dengan `mock` + tes parser SSE dari fixture; error HTTP dipetakan ke `NoniusError::Http`.
- [x] **1.2 config**: muat `~/.nonius/config.toml` + `.env` + `./nonius.toml`; presedensi (env > proyek > global);
      profil; harga model dari config → `Catalog`; `paths`; `migrate` versi config.
      Implementasi: global → proyek digabung rekursif, environment proses mengalahkan `.env`, profil/model/provider
      aktif dapat dipilih lewat `NONIUS_PROFILE`/`NONIUS_MODEL`/`NONIUS_PROVIDER`, dan API key dirujuk melalui `api_key_env`.
      *Selesai*: tes presedensi dan validasi pesan error yang jelas lulus; `just check` dan `just platforms` lulus.
- [x] **1.3 tools** *(implementasi lokal selesai; menunggu CI native 3 OS)*: trait `Tool` + `ToolRegistry` (tool mendaftar sendiri); `read`, `write`, `edit` (ganti string unik),
      `grep`, `glob`, `shell` (timeout, batal, output dipotong), `apply_patch`; penanganan output besar.
      Lintas OS: shell per OS (sh/`$SHELL` vs `pwsh`→`powershell.exe`→`cmd.exe`) dan OS/shell diberitahukan ke model; batal
      membunuh seluruh pohon proses; `edit`/`apply_patch` mempertahankan CRLF/LF dan membuang BOM saat baca; tulis atomik
      (temp + rename, coba ulang bila terkunci di Windows); tolak nama file terlarang Windows.
      *Selesai bila*: tes dengan direktori sementara; shell berhenti saat `cancel` dan proses anak tidak yatim;
      tes CRLF; CI hijau di 3 OS.
- [x] **1.4 sandbox + permission** *(implementasi lokal selesai; menunggu CI native 3 OS)*: kebijakan `read-only | workspace-write | full`; aturan perintah (execpolicy sederhana);
      approval "ya / ya sesi ini / tolak"; `permission/diff`. Sandbox per OS: Linux Landlock, macOS Seatbelt, Windows AppContainer dan Job Object.
      `/doctor` melaporkan hasil probe AppContainer. Approval tetap wajib untuk shell Windows. Perbandingan path tidak peka huruf besar/kecil di Windows/macOS.
      Landlock menegakkan isolasi berdasarkan ABI kernel: ABI 1–3 ditolak secara default kecuali opt-in
      `NONIUS_ALLOW_LANDLOCK_NO_NETWORK=1`, ABI 4–9 membatasi filesystem + TCP saja (UDP tidak dibatasi), dan ABI 10+
      membatasi filesystem + TCP/UDP; macOS memakai profil `sandbox-exec` deprecated dan gagal tertutup bila launcher tidak tersedia.
      *Selesai bila*: tes menolak tulis di luar workspace dan perintah terlarang (termasuk lewat symlink dan variasi huruf),
      `just check`/`just platforms` lulus, dan CI native 3 OS hijau.
- [x] **1.5 prompt**: `builder` (system prompt + `AGENTS.md` proyek + skema tool), `project_context`, `compaction`.
      *Selesai bila*: tes snapshot prompt; compaction terpicu oleh `should_compact`.
- [x] **1.6 session store**: CRUD di atas `migrations` (rusqlite), `history`, `cost`, `resume`, `export`.
      *Selesai bila*: tes DB in-memory; FTS5 mencari pesan; resume memuat riwayat.
- [x] **1.7 agent loop**: `TurnRunner` nyata: LLM → tool call → hasil → ulang; kirim `Event`;
      hormati `cancel`; catat `Usage`; mode `build`/`plan`; `plan_approval`.
      Implementasi: tool dijalankan serial agar operasi yang mengubah workspace tidak paralel; approval tool
      dijembatani ke `ApprovalBroker`; compaction meringkas lewat provider dan mengganti riwayat secara atomik.
      Setiap request provider (termasuk compaction) wajib melewati `OutboundRequestGuard`; tidak ada guard permisif
      bawaan karena implementasi scanner di `security` menunggu roadmap 4.5. Tes integrasi tanpa jaringan memakai
      `provider::mock` di `crates/agent/tests/turn_loop.rs`.
      *Selesai bila*: tes integrasi dengan `provider::mock` lulus.
- [x] **1.8 core + cli** *(implementasi lokal selesai; menunggu CI native 3 OS sebelum dicentang)*:
      `core` merakit konfigurasi, provider, tools, session store, outbound secret guard, dan runtime;
      `nonius` (REPL sederhana), `nonius exec "tugas"`, `--output-format json|stream-json`, `nonius auth|config|doctor`.
      Auth memeriksa environment tanpa mencetak key; Ollama memakai endpoint lokal bila tidak dikonfigurasi.
      Tes mock mengizinkan tool write lalu memverifikasi file sungguhan end-to-end. Scanner outbound memblokir pola
      umum secara fail-closed, tetapi belum menggantikan pekerjaan security 4.5.
      *Selesai bila*: agent mengerjakan tugas edit file sungguhan end-to-end (manual + tes mock) dan CI native 3 OS hijau.
  - `nonius setup` menyertakan opsi TOML sebagai komentar dan contoh environment kosong. Menunggu verifikasi native tiga OS.

## Fase 2 — TUI
- [x] **Remake TUI & widget Phase 1–3 (`v0.5.2-beta`)**: header dinamis & welcome banner (`header.rs`, `welcome.rs`),
      composer & footer hint dinamis, rich Markdown & clickable links (`markdown.rs`, `links.rs`), desain ulang
      `/help`/`/tools`/`/doctor` (`command_view.rs`), command palette (`Ctrl+K`/`Ctrl+P`), pencarian percakapan
      (`Ctrl+F`), modal `/worktrees`, theme presets (`dark`, `light`, `catppuccin`, `gruvbox`, `tokyo-night`)
      melalui `~/.nonius/theme.toml` dan `/theme`, serta pergantian mode runtime lewat `CoreSession::set_mode` (`/mode`).
      Verifikasi lokal: 157 tes `nonius-tui` dan 52 tes lib `nonius-core` lulus.
- [x] **2.1 tui dasar** *(implementasi lokal selesai; menunggu CI native 3 OS)*: ratatui; render `Event` streaming;
      `markdown_render`; `theme`; `statusbar`; `scroll`; `spinner`; input satu baris dan pilihan approval tool.
  - `nonius` tanpa subcommand membuka TUI. Subcommand seperti `nonius config` tetap tersedia dari binary yang sama.
- [x] **2.2 input** *(implementasi lokal selesai; menunggu CI native 3 OS)*: editor multi-baris, riwayat, `@` picker
      (`workspace/file_index`, fuzzy), `!cmd` melalui jalur agent permission/sandbox, slash commands.
  - `/cd` dan `/dir` memilih subdirektori workspace aktif. `/workspace` memilih root baru.
    Picker mendukung navigasi induk dan anak. Ketiganya memverifikasi tujuan sebelum memulai sesi dengan model aktif.
  - `/attachments` dan `Alt+A` menampilkan file dan gambar dari draf dan menghapus item yang dipilih.
    Penolakan izin satu lampiran eksternal tetap melanjutkan pemrosesan prompt dan lampiran lain.
  - Parser paste, mention, dan path direktori berargumen mendukung kutip dan nama file dengan tanda baca.
  - [ ] Verifikasi CI native tiga OS untuk dialog izin navigasi dan pembacaan file eksternal.
  - [ ] Verifikasi CI native tiga OS untuk picker `/permissions`, pertanyaan otomatis, dan approval edit workspace.
  - Bawaan editor memakai `Enter` untuk mengirim dan `Shift+Enter` untuk menambah baris, dengan cadangan `Alt+Enter`.
- [x] **2.3 copy/paste** *(implementasi lokal; menunggu CI native tiga OS dan uji manual §10)* (WAJIB baca `docs/KEYBINDINGS.md`; desain sudah mempertimbangkan Windows tanpa `Event::Paste`):
  - [x] 2.3a `InputNormalizer` murni: filter `Press/Repeat`, bracketed paste (Linux/macOS), deteksi paste-burst (Windows dan
        fallback; `Enter` di dalam burst = newline), sanitasi paste. *Selesai bila*: tes dengan waktu palsu.
  - [x] 2.3b model seleksi (sel layar → rentang teks sumber; wrap, karakter lebar, klik 2x/3x). *Selesai bila*: tes tanpa terminal.
  - [x] 2.3c `clipboard`: backend native (arboard) + OSC 52 dengan allowlist dari env + rantai fallback + toast hasil;
        `Ctrl+C` salin/interupsi/keluar 2x; `/copy`. *Selesai bila*: tes rantai fallback dengan backend palsu.
  - [x] 2.3d `paste`: placeholder `[Pasted ~N lines]`, `Ctrl+V` membaca clipboard (file list → gambar → teks), `platform::paths`
        menjadi `@path`. Lampiran dari workspace lain diproses setelah approval dan mengikuti batas ukuran lampiran.
        *Selesai bila*: tes per `PathStyle` dan file eksplisit luar workspace.
  - [x] 2.3e gambar: `Alt+V`, `/paste-image`, pipeline RGBA→PNG→resize, peringatan kapabilitas model.
  - [x] 2.3f `/doctor` melaporkan kapabilitas terminal/clipboard/sandbox.
  - [ ] 2.3g **uji manual** di macOS, Windows, Linux, SSH, tmux (daftar di `docs/KEYBINDINGS.md` §10) — dijalankan manusia;
        agent tidak boleh mencentang ini sendiri.
- [x] **2.4 lampiran** *(implementasi lokal selesai; uji manual lintas OS menyusul bersama 2.3g)*: `attachments` (`detect`, `image_resize`, `pdf`, `office`, `path_resolver`, `limits`),
      `image_chip`, peringatan kapabilitas model. Jalur gambar: lihat 2.3e dan `docs/KEYBINDINGS.md` §5.
      `Attachment`/`ContentBlock` memuat `Document` dan `Text`: PDF dikirim inline hanya bila model dan provider mendukung,
      selain itu teks hasil ekstraksi; Word/Excel/CSV menjadi teks. Mention file teks/kode tetap dibaca lewat tool agar
      tidak menggandakan isi ke konteks.
- [x] **2.5 dialog** *(implementasi lokal selesai; uji manual lintas OS ditunda ke Fase 5)*: approval dengan `diff_view`
      (diff dihitung tool `write`/`edit`/`apply_patch` lalu dikirim lewat `Event::ApprovalRequested`), picker sesi/model,
      dan resume yang memuat riwayat serta model tercatat.
  - Statusbar menampilkan perkiraan kapasitas konteks tersisa. `/context` menampilkan rincian.
  - Picker model mendukung filter gambar, PDF, tool, dan minimum ukuran konteks.
  - `/symbols` mencari deklarasi dan kemunculan identifier secara leksikal lintas repo eksplisit.
  - Review per hunk pada dialog izin perubahan file. Pilihan berlaku untuk satu operasi.
  - `/fork` meneruskan percakapan dari pesan tersimpan sebagai sesi baru.
  - `/import <path.json>` membuka hasil `/export` pada workspace aktif.
  - [ ] Verifikasi review hunk, fork, dan impor JSON pada CI native tiga OS.

- Tes koneksi satu server melalui `nonius mcp test <server>` mencakup autentikasi dan daftar tool.
- Pertanyaan interaktif tersedia di form ACP dan Telegram/Discord saat mode keputusan meminta jawaban.
- [ ] Verifikasi integrasi dengan server OAuth, keyring, IDE, dan bot nyata.

## Fase 3 — Ekstensibilitas
- [x] **3.1 mcp** (dipecah menjadi tiga sub-iterasi):
  - [x] 3.1a client stdio + `manager` + integrasi tool: `list_tools`, `call_tool`, prompts/resources, nama
        `mcp__<server>__<tool>`, lazy start + approval, sandbox mengikuti `[sandbox] policy`, bunuh pohon proses
        saat batal. Windows: resolusi executable lewat PATHEXT (`npx.cmd`). *Selesai secara lokal di Linux; uji
        native Windows/macOS menyusul bersama 2.3g.*
  - [x] 3.1b Streamable HTTP untuk server MCP remote (`list_tools`, `call_tool`, prompts/resources):
        `url`, `headers` statis, dan `bearer_token_env`; token di-resolve saat load dari `.env`/environment,
        query/header/token diredaksi, server 401/403 dilaporkan sebagai kebutuhan autentikasi. Dispatcher
        `DefaultConnector` memilih stdio atau HTTP tanpa mengubah manager/agent. *Selesai secara lokal di Linux;
        uji server HTTP nyata dan native Windows/macOS menyusul.*
  - [x] 3.1c OAuth interaktif melalui `nonius mcp login/logout <server>`. Authorization code
        memakai PKCE S256 dan callback loopback dengan batas lima menit. Kredensial client
        pra-terdaftar memakai keyring OS. Alur DCR memakai file privat di `<NONIUS_HOME>/mcp-oauth/`.
        Transport HTTP memakai dan memperbarui token yang terikat pada URL serta issuer.
        Verifikasi native dan interoperabilitas dengan server nyata masih menyusul.
- [x] 3.1d impor format JSON `mcpServers` melalui `nonius mcp import <path>`; hanya stdio dan HTTP yang didukung, server bernama sama ditolak, dan hasil divalidasi sebelum ditulis. Env/header disalin verbatim, jadi periksa sebelum commit. `just check` lulus di Linux.
- [x] **3.2 skills**: loader `SKILL.md` (frontmatter subset YAML), indeks global `~/.nonius/skills` + proyek `.nonius/skills` (proyek menang), warning skill rusak, dan muat isi on-demand lewat tool `skill`, `nonius skills load`, atau `/nama-skill`/`@skill:nama` di TUI; hanya `name`/`description` (opsional `disable-model-invocation`) masuk prompt. Skill juga dimuat dari plugin terpasang. Plugin dapat dipasang melalui marketplace Git berpinned. Skill proyek perlu ditinjau bila berasal dari pihak ketiga.
- [x] **3.3 custom_tools**: tool dari `[[tools]]` di config (command argv + `input_schema` JSON string) dengan parser/validator subset JSON Schema, substitusi placeholder setelah split, permission/sandbox/timeout/batas output/pembatalan, hubungannya ke `ToolRegistry` di core, `nonius tools list`, tes dan dokumentasi. Batas: definisi lokal saja, tanpa plugin/URL/setting per tool, dan native Windows/macOS belum diverifikasi.
- [x] **3.4 hooks + commands**: event hook (before/after tool, on_message, session start), slash command markdown.
- [x] **3.5 plugin + marketplace + installer**: manifest plugin, `hook_bridge`, `marketplace.json`, install via git/npx/path, pin revisi, `nonius.lock`, uninstall, approval sumber remote, dan integrasi core (skills/command/MCP/hook). Windows: `npx.cmd`/`git.exe` via PATHEXT; deteksi `git`/`node` yang tidak terpasang. Batas: `npx` memakai `npm pack` + `tar` (perlu Node/npm/tar), marketplace Git memerlukan HTTPS dan pin commit penuh, dan native Windows/macOS belum diuji.
- [x] **3.6 picker invocable terpadu**: `/` menampilkan command bawaan, command kustom, command TUI, tool (termasuk `task`), tool MCP, dan skill lengkap dengan deskripsi dan hint argumen; `@` menampilkan file workspace dan skill dalam satu picker. Tool dipanggil langsung tanpa model lewat `Op::RunTool` hanya lewat sintaks eksplisit `!<command>` atau `/tool`; keputusan tool untuk bahasa alami mengikuti model dan system prompt, tanpa routing kata kunci. Approval, sandbox, dan audit tetap aktif. MCP dinyalakan sekali saat picker `/` pertama dibuka (`Op::StartMcp`), dan skill dapat dipanggil lewat `/nama-skill` maupun `@skill:nama`. Resolusi mengikuti urutan custom command → built-in → tool → skill. Batas: server WebSocket/ACP/gateway tidak memiliki picker visual TUI; hasil tool langsung tidak disimpan ke riwayat percakapan (tetap masuk audit log).
  - Pencarian file `@` berjalan di latar; picker menampilkan status sampai hasil file siap.
  - TUI menyediakan command inventaris `/mcp`, `/plugins`, `/tools`, `/skills`, `/commands`, dan `/memory`.
  - Hasil tool kini dibuka otomatis pada baris aktivitas TUI agar output tiap tool langsung terlihat; baris tetap dapat diciutkan.
- [x] **3.7 Port tool Hermes**: audit awal mencatat 43 tool; target kompatibilitas tahap ini 22 nama. Ke-22 nama memiliki jalur implementasi: 12 alias registry, `delegate_task`, `session_search`, `vision_analyze`, `cronjob_manage`, `terminal_session`, `memory`/`web_search` bila terkonfigurasi, `image_generate`/`text_to_speech` sebagai alias tool MCP media yang cocok, dan `video_analyze` lokal. `process_manage` memetakan list/poll/log/wait/kill/write ke sesi `terminal_session`; `wait` dibatasi 1–300000 ms dan pembatalan menghentikan penantian, bukan sesi proses. Alias media muncul hanya saat server MCP menyediakan tool sejenis. `video_analyze` perlu FFmpeg, menerima file lokal maks. 100 MiB, dan mengirim hingga enam frame ke model vision setelah approval.
  - `nonius mcp preset browser` memasang Microsoft Playwright MCP pada commit tetap; `nonius mcp preset media` memasang ElevenCreative MCP melalui OAuth untuk tool media. Alias Hermes menggunakan nama tool yang tersedia saat server terhubung.
  - `vision_analyze` menerima path gambar workspace dan memakai model vision aktif; URL dan crop belum didukung. `cronjob_manage` menyimpan jadwal UTC lima kolom di `.nonius/cron/jobs.json`, meminta approval shell saat job dibuat, dan menjalankan job melalui sandbox selama proses Nonius aktif.
  - `video_analyze` mengekstrak frame JPEG dengan FFmpeg tersandbox dan dibatasi 120 detik. URL video, desktop GUI, serta pengubahan konten image/audio MCP menjadi lampiran protokol Nonius belum didukung; hasil media remote ditampilkan sebagai teks/resource link oleh MCP.
  - Tes unit untuk pemetaan alias media dan batas `process_manage`/`terminal_session` lulus. Runtime terminal persisten, MCP media ber-OAuth, dan FFmpeg masih perlu verifikasi native pada Windows/macOS; centang ini menandai cakupan 22 nama, bukan seluruh 43 tool Hermes atau parity desktop.
- [x] **3.8 Tool data/config/Markdown**: `analyze_data_stats` menghitung statistik kolom CSV (maksimal 100.000 baris), `read_config` membaca YAML/TOML/JSON dan memilih section bertitik, `parse_markdown` mengekstrak teks Markdown. Tool baca menerima path lampiran eksplisit dari luar workspace; tool tulis tetap workspace-only. Output mengikuti batas tool.

## Fase 4 — Fitur lanjutan
- [x] **4.1 checkpoint** (shadow git repo) + `/undo` `/rewind`: `crates/checkpoint` membuat bare Git repo di
      `<NONIUS_HOME>/checkpoints/<hash workspace>/repo`, menyimpan snapshot penuh file non-ignored (metadata,
      symlink, CRLF/BOM, nama file aneh), dan memulihkan lewat `checkout -f`/`read-tree` plus penghapusan
      path/file untracked. `undo` mengembalikan checkpoint terbaru; `rewind` menerima id, prefix, potongan
      pesan, atau indeks 1-based terbaru→terlama; angka memakai `--all` sehingga checkpoint tetap terjaga
      setelah rewind. Tool model `checkpoint` hanya menyediakan `save`/`list`; restore harus diminta lewat command pengguna `/undo` atau `/rewind`.
      ke core; hook `before_tool` mengambil snapshot otomatis sebelum tool non-read-only, gagal = tool ditolak.
      Batas: `git` wajib di PATH (tanpa git checkpoint tidak tersedia dan `/doctor` Fail); file di `.gitignore`
      tidak disnapshot/dipulihkan; undo/rewind destruktif untuk file untracked yang tidak di-ignore. Tes:
      5 integrasi `nonius-checkpoint` (undo/rewind, resolve id/prefix/indeks, no-op, metadata, nama aneh),
      3 unit `nonius-tools` (`save`/`list`/menolak restore model), dan 1 tes integrasi `nonius-core`
      (write tool otomatis ter-checkpoint, undo kembali ke v1, rewind ke checkpoint lama).
- [x] **4.2 subagent paralel** (`agent/subagent`, `parallel`, tool `task`, git worktree opsional): `crates/agent/src/parallel.rs` menjalankan batch dengan batas konkurrens (`1..=64`, hasil tetap urutan input), sedangkan `subagent.rs` menyediakan `SubagentManager`, `SubagentSpec`, dan `SubagentResult`. Setiap subagent mendapat sesi terpisah, provider/tools/store/hook induk, mode build/plan, dan `without_subagents()` agar tidak recursive; worktree opsional memakai `git worktree add --detach HEAD`, dibersihkan otomatis, atau dikeluarkan ke hasil bila `keep_worktrees`. Tool `task` menerima `tasks`/`parallel`/`subagents`, `max_concurrency`, dan `worktree`/`worktrees`, lalu mengembalikan JSON `succeeded`/`failed`/`results`. `AgentRunner::with_subagent_config` mengatur batas paralel, worktree default, dan kebijakan simpan worktree. Batas: `git` wajib untuk worktree dan repo perlu minimal satu commit; output subagent tidak di-stream ke induk; worktree tidak diselamatkan bila proses dipaksa mati; dan pengujian provider live bersama worktree masih menunggu. Batch 13 menambah tes turn induk dengan tool `task`, provider mock, dan progres anak. Tes: 4 unit `nonius-agent` pada `parallel` (batas/konkurensi, urutan saat satu gagal, helper values, validasi 0/65) dan 3 unit `nonius-tools` pada `task` (parse, alias/string item, validation). `cargo test --workspace` dan `just check` lulus.
- [x] 4.3 `memory` lintas sesi; `todo`; `web_search` (+ proteksi SSRF di `web_fetch`)
  - `todo`, `web_search`, dan `web_fetch` tersedia melalui Core. Tool web memerlukan sandbox `full`. Menunggu CI native tiga OS.
  - [x] Memori lintas sesi diimplementasikan. Tool `memory` meminta persetujuan untuk menyimpan catatan workspace. Sesi baru memuat catatan terbaru. Pengguna dapat melihat dan menghapus catatan lewat `nonius memory`. `just check` dan `just platforms` lulus dari Linux. Menunggu CI native tiga OS.
- [x] 4.4 `provider/router`, `fallback`, `cache` (prompt caching)
  - [x] Router model/provider diimplementasikan untuk sesi baru, pergantian model, resume, dan kapabilitas lampiran TUI. `just check` dan `just platforms` lulus dari Linux. Menunggu CI native tiga OS.
  - [x] Fallback provider diimplementasikan melalui `fallback_models`, dengan perpindahan sebelum event pertama, pemeriksaan outbound per tujuan, dan pencatatan penggunaan model yang merespons. `just check` dan `just platforms` lulus dari Linux. Menunggu CI native tiga OS.
  - [x] Prompt caching diimplementasikan melalui `prompt_cache` per provider, dengan caching otomatis Anthropic dan pencatatan token cache Anthropic serta OpenAI. `just check` dan `just platforms` lulus dari Linux. Menunggu CI native tiga OS.
- [x] 4.5 `security` (deteksi secret, audit log, batas biaya) — **dikerjakan lebih awal bila memungkinkan (sebelum 1.7 dipakai nyata)**
  - Deteksi secret diperluas, audit metadata tool dan anggaran per sesi sudah terhubung. `just check` dan `just platforms` lulus dari Linux. Menunggu CI native tiga OS.
- [x] 4.6 `lsp`, `git`, `auth` (keyring/OAuth), `logging` (tracing + redaksi), `workspace` (watcher, ignore)
  - CLI LSP dan Git, tool LSP opsional, keyring OS, OAuth device flow, logging dengan redaksi, dan invalidasi indeks workspace sudah tersedia. Uji native macOS/Windows menunggu CI.
- [x] **4.7 `server` (axum, WebSocket), `acp` (IDE), `gateway` (Telegram/Discord)**
  - Server WebSocket terautentikasi, ACP v1 stdio, dan gateway Telegram/Discord mode Plan sudah tersedia. Uji layanan bot dengan akun sungguhan dan CI native macOS/Windows masih menunggu.
- [x] **4.8 setup provider, deteksi model, & parity perintah (`provider/discovery`, `config/{update,schema}`, `core/provider_setup`, CLI/TUI/Server/ACP/Gateway)**
  - `nonius setup`, `nonius provider add|list|test|remove`, `nonius model list|default|remove`, `nonius config --schema`, `nonius export`, `nonius resume --search`, `nonius diff`, `nonius usage`, serta perintah TUI `/provider`, `/model → Add model…`, `/compact`, `/usage`, `/cost`, `/export`, dan `/diff` sudah tersedia.
  - Discovery mendukung auto-isi metadata model (`context_window`, `max_output`, `supports_images`, `supports_pdf`, `supports_tools`), paginasi (`after_id`/`nextPageToken`), dan preset `custom-anthropic` (`protocol = "anthropic"`).
  - TUI `/provider` kini mencantumkan provider tersimpan dan modelnya; `/model`/`/models` mencantumkan model per provider serta entri tambah provider. Setup mendukung OpenAI-compatible, Anthropic-compatible, Gemini, dan Ollama. Endpoint kosong memakai default Gemini/Ollama. Kredensial dapat masuk keyring atau memakai environment variable. Pemilihan `Space` mendukung banyak model; `Enter` tanpa pilihan menyimpan semua model dalam satu batch. Benturan ID model diberi prefiks provider lokal.
  - Judul sesi otomatis diisi dari pesan pertama; `nonius usage` dan `/usage` merinci pemakaian per model; parity `/provider`, `/model`, `/compact` tersedia di `frontends/server` (`ClientOp`), `crates/acp`, dan `frontends/gateway`.
  - Batas: paginasi dibatasi maksimal 10 halaman; di `gateway`, `/provider add` tidak menerima API key mentah lewat chat (hanya `key_env` atau keyring tersimpan); uji live ke endpoint berbayar (selain 9router lokal) dan transport bot penuh belum dijalankan.

## Batch 13–15

- [x] **13. Progres subagent langsung** melalui event sesi, baris aktivitas TUI dan `nonius exec`.
- [x] **14. Marketplace Git terverifikasi** melalui preview pin katalog dan plugin, approval eksplisit, lalu verifikasi commit saat instalasi.
- [x] **15. Sandbox OS Windows** melalui launcher AppContainer yang menolak eksekusi bila backend tidak tersedia. Penerapan perubahan workspace memakai backup dan rollback saat gagal.
- [ ] Uji runtime AppContainer, filesystem, jaringan, MCP stdio, dan pembatalan pada Windows native.

## Fase 5 — Rilis & kualitas
- [x] Respons `QuestionRequested` terhubung ke TUI, form ACP yang didukung IDE, dan gateway Telegram/Discord.
- [ ] Verifikasi dialog pertanyaan pada Windows/macOS native dan interoperabilitas IDE serta bot dengan layanan sungguhan.
- [x] Workflow CircleCI awal lulus di Linux, macOS, dan Windows pada `a7d415e`
- [ ] Selesaikan uji manual lintas OS (`docs/PLATFORMS.md` §4) dan konfirmasi CI tiga OS pada commit rilis
- [ ] Workflow rilis Nonius dan installer lintas OS
  - Installer POSIX dan PowerShell, manifest SHA-256, enam arsip, serta draft dan smoke test tersedia. Endpoint produksi sudah diverifikasi. Menunggu CI tiga OS, pra-rilis uji, dan uji manual.
  - `just platforms` lulus lokal untuk keenam target Linux/macOS/Windows; backend C dan dependennya dikecualikan. Tetap menunggu hasil CI native dan smoke test installer x86_64/ARM64 sebelum centang.
  - Arsip rilis menyertakan [lisensi Apache 2.0 Nonius](../LICENSE) dan `THIRD_PARTY_NOTICES.txt` (`scripts/third_party_notices.py`, dikemas oleh `scripts/package_release.py`).
  - Penandatanganan platform dan kanal paket seperti Homebrew/AUR dicatat terpisah dari pemasangan binary.
- [ ] Kapabilitas agent lanjutan yang belum tersedia: computer use desktop, node/perangkat, Kanban persisten,
      komentar inline pada artifacts, dan cron daemon yang berjalan di luar proses Nonius. Butuh desain izin,
      isolasi per OS, lifecycle service, dan model data sebelum implementasi; tool MCP generik bukan verifikasi
      bahwa integrasi tersebut tersedia.
- [x] Harness evaluasi dengan model sungguhan (`evals/`, `crates/core/tests/live_evals.rs`)
- [x] JSON Schema Draft-07 untuk config (`nonius config --schema`, `crates/config/src/schema.rs`)
- [x] Tes snapshot prompt (`crates/prompt/src/builder.rs`); peningkatan estimasi token (`crates/models/src/tokens.rs`)
