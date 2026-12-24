# Status proyek

Terakhir diperbarui: 20 Des 2026 (`v0.7.0`). Perbarui file ini di akhir setiap sesi kerja.
Ringkasan otomatis per crate: `./scripts/status.sh`.

## Perbaikan terbaru

- **Rilis `v0.7.0` (hardening context/routing/CLI/UX, startup fix, & polish picker)**:
  - **Context hardening**: relevance ranking + mtime cache (`repo_map_cache.rs`), reconnect/timeout/filter diagnostik LSP (`lsp_resilience.rs`), error/timeout MCP standar + status `/doctor` + guard izin tool destruktif (`mcp_health.rs`).
  - **Routing & CLI**: `FallbackRouter` + indikator statusbar `↪ {model}`, `SessionStatsTracker` (`routing_stats.rs`), skema JSON stabil + exit code deterministik `nonius exec --json` dan `WatchGuard` debounce/cap (`exec_watch.rs`).
  - **UX & Config**: toggle & deteksi konflik `/skills` (`skills_view.rs`), `~/.nonius/keybindings.toml` preset `default`/`vim` + deteksi konflik (`keybindings.rs`).
  - **Stabilitas startup**: broad-root guard (`/`, `/home`, ancestor `$HOME`), `Invalidation::watch` dipindah ke background `warm()`, batas `MAX_WALK_ENTRIES` dan skip folder berat di luar repo git.
  - **Conversation & Plan UX**: spacing 1 baris antar giliran, baris `Info` muted/collapsible tanpa duplikasi teks, gating `[Plan]` mode agar Q&A biasa tidak memicu modal approval (`looks_like_actionable_plan`).
  - **Unified picker polish**: picker `ChoicePickerState` untuk `/mode`, `/theme`, `/export`; divider `─` dan highlight baris terpilih (`NO_COLOR`-safe) diseragamkan di `dialogs.rs` dan `ui/onboarding.rs`.
  - Verifikasi lokal: `cargo check --workspace` **0 warning**, **195/195 tes `nonius-tui` lulus**, **13/13 `nonius-workspace` lulus**, **10/10 tes terarah `nonius-core` lulus**, **3/3 `exec_watch` lulus**; binary `.bin/nonius` dibangun ulang.

- **Rilis `v0.6.2` (seluruh modul TUI & Core terhubung)**:
  - Modal `/sessions` (resume, rename, delete, fork), `/worktrees`, wizard onboarding `/init`, dan kartu diagnostik post-edit (`diagnostics.rs`).
  - Peringatan konteks >80% + `/compact`, perintah git `/diff` & `/status`, `/export [md|json]` dengan redaksi rahasia.
  - Auto-checkpoint (`Core::maybe_auto_checkpoint`), autocomplete perintah kustom (`.nonius/commands/`, `~/.nonius/commands/`).
  - Countdown retry streaming, fallback `NO_COLOR` / ASCII, scrollbar + `↓ New messages`, viewport clipping (2.000+ baris), dan fuzzy `@file` picker dengan side preview.
  - Verifikasi lokal: **185 tes `nonius-tui` lulus**, **5 tes terarah `nonius-core` lulus**, `cargo check --workspace` **0 warning**.

- **Remake TUI & runtime `/mode` (`v0.5.2-beta`)**: header dinamis, welcome banner,
  composer & footer hint dinamis (Idle / Running / Approval / Trust modal), rich Markdown & badges,
  clickable URLs/paths/commands, desain ulang `/help`/`/tools`/`/doctor`, theme presets
  (`dark`, `light`, `catppuccin`, `gruvbox`, `tokyo-night`) via `~/.nonius/theme.toml` dan `/theme`,
  command palette (`Ctrl+K`/`Ctrl+P`), pencarian percakapan (`Ctrl+F`), modal `/worktrees`,
  serta widget Phase 1–3 di `frontends/tui/src/ui/`. Pergantian mode runtime terhubung lewat
  `CoreSession::set_mode` dan `/mode`. Verifikasi lokal: **157 tes `nonius-tui` lulus** dan
  **52 tes lib `nonius-core` lulus**.

- Input bahasa alami tetap diputuskan model berdasarkan tujuan dan konteks; tidak ada routing
  berdasarkan kata kunci. Hanya sintaks eksplisit `!<command>` dan `/tool` yang memanggil tool tanpa
  model. Prompt meminta pemilihan tool proaktif berdasarkan schema, rangkaian tool untuk tugas
  multi-langkah, dan verifikasi hasil. Tes routing prompt, fmt, serta Clippy lulus; tes workspace
  belum selesai. `.bin/nonius` masih binary lama.
  Rebuild binary lokal juga dihentikan setelah linker menunggu tanpa progres; `.bin/nonius` masih binary lama.
- Prompt agent kini mewajibkan aksi workspace memakai tool yang sesuai, verifikasi file sebelum menyebut lokasinya,
  dan pelaporan hasil perintah. Loop tool yang mengulang input identik ditekan; pengulangan berulang menghentikan
  giliran dengan error eksplisit. Tes regresi `df -h` ter-sandbox selesai dan menghasilkan keluaran.
  `just check` lulus; binary lokal `.bin/nonius` dibangun ulang dan `nonius doctor` lulus.
- Empat live eval berhasil pada 9router lokal (`http://localhost:20128/v1`, model
  `nous/upstage/solar-mini4:free`): discovery + tool call, compaction, fallback, dan Anthropic proxy.
  API key hanya dipakai di environment proses dan tidak disimpan ke workspace.
- Konfigurasi proyek tidak lagi memerlukan `NONIUS_TRUST_PROJECT_CONFIG`; tool jaringan meminta
  approval satu kali pada semua kebijakan sandbox. `web_fetch` mengubah HTML statis jadi teks.
  `just check` lulus pada 14 Des 2026; empat live eval tetap dilewati karena perlu API key.
- Hasil tool TUI kini terbuka otomatis saat tool berjalan dan tetap dapat diciutkan dengan klik.
  Semua tool dari model melewati `AgentRunner::run_tool_call` dan event `ToolOutput` yang sama;
  tidak ditemukan jalur tool lain yang menyembunyikan output secara terpisah.
- Audit kapabilitas: read/write/edit/patch, shell, terminal session, web fetch/search, MCP Playwright,
  todo, vision, media MCP, memory, session search, subagent, gateway Telegram/Discord, dan cron tersedia
  lewat tool bawaan atau konfigurasi. Batas: web search perlu API key; browser/media perlu MCP terpasang;
  todo hanya untuk sesi aktif; cron berhenti saat Nonius keluar. Computer use desktop, persistent Kanban,
  artifact dengan anotasi komentar, cron daemon di luar proses, dan nodes/perangkat belum ada.
  Ollama lokal sedang tidak berjalan, jadi uji live provider belum dapat dilakukan. `just check` lulus;
  binary `.bin/nonius` dibangun ulang, `nonius doctor` lulus, dan `nonius tools list` memverifikasi registry aktif.
- `just check` lulus di Linux pada perubahan ini: fmt, Clippy workspace dengan `-D warnings`,
  dan semua tes workspace. Empat tes live eval dilewati karena perlu endpoint model dan kunci API.
- [x] **3.7 Port tool Hermes**: 22 nama target kini memiliki jalur implementasi. Ditambah alias media MCP
  (`image_generate`, `text_to_speech`) dan `video_analyze` lokal dengan ekstraksi frame FFmpeg
  tersandbox, approval, batas ukuran 100 MiB, dan pembatalan. FFmpeg dan MCP media hanya
  tersedia bila terpasang/terkonfigurasi; URL video dan lampiran media MCP belum didukung.
  `just platforms` lulus pada enam target, tetapi skrip mengecualikan `nonius-agent`; pemeriksaan
  compile lintas target untuk perubahan agent ini belum terbukti. Runtime native macOS/Windows
  masih perlu CI/native verification.

## Snapshot terverifikasi

- Implementasi fitur 1–15 tersimpan sampai commit lokal `1580ef9`.
  `origin/main` terakhir yang diverifikasi berada pada `6227ff0` untuk batch 10–12.
- Binary debug lokal `.bin/nonius`, yang dipanggil melalui `~/.local/bin/nonius`,
  melaporkan commit `1580ef92f441db94b9516c2dace6fcae5bea3734`.
- `just check` pada checkout terpisah untuk commit tersebut lulus di Linux dengan
  **668 tes lulus dan 4 dilewati**. Format dan Clippy dengan `-D warnings` lulus.
- Empat tes `live_evals` dilewati secara bawaan karena memerlukan endpoint model
  dan `NONIUS_EVAL_API_KEY`: `eval_openai_discovery_and_tool_calling`, `eval_compaction`,
  `eval_fallback_to_live_model`, dan `eval_anthropic_proxy`.
- `just platforms` lulus dari Linux untuk Windows GNU, macOS ARM64, dan macOS x86_64
  pada crate yang dicakup skrip. Uji runtime native Windows/macOS untuk perubahan
  terbaru masih menunggu, termasuk filesystem dan jaringan AppContainer.
- Build debug lokal dan smoke test CLI marketplace preview serta approval lulus.
  Rust minimum yang dideklarasikan sekarang **1.90**. Tes minimum Rust 1.90 belum dijalankan.

Workspace juga memuat perubahan lokal lain. Angka verifikasi di atas berlaku untuk
checkout commit `1580ef9`. Bagian perkembangan historis di bawah menyimpan hasil
pengujian per tahap. Dokumen di `docs/audit/` merekam snapshot audit bertanggal,
sedangkan `docs/superpowers/` memuat rencana dan desain saat ditulis.

`nonius setup`, `nonius provider add|list|test|remove`, `nonius model list|default|remove`,
`nonius config --schema`, `nonius export`, `nonius resume --search`, `nonius diff`, `nonius usage`,
serta perintah TUI `/provider`, `/model → Add model…`, `/compact`, `/usage`, `/cost`,
`/export`, dan `/diff` sudah tersedia. Discovery mendeteksi metadata model, mengikuti
paginasi, dan mendukung `custom-anthropic`. Judul sesi otomatis diisi dari pesan pertama;
`evals/` sudah lulus terhadap 9router lokal (`nous/upstage/solar-mini4:free`).
Model yang baru ditambahkan memakai `supports_tools = true` secara default; discovery provider tidak lagi mematikan tool secara otomatis.
TUI `/provider` menampilkan provider tersimpan dan model hasil discovery. `/model` serta `/models` mengelompokkan model menurut provider dan menyediakan `Add provider…`. Setup mendukung OpenAI-compatible, Anthropic-compatible, Gemini, dan Ollama. Endpoint kosong memakai default Gemini/Ollama. Kredensial dapat dimasukkan ke keyring atau diambil dari environment variable. `Space` memilih banyak model; `Enter` tanpa pilihan menambahkan semua model hasil discovery. Satu batch disimpan lewat satu perubahan config. Benturan ID model antarprovider memakai prefiks provider lokal (`provider::model`); request API tetap memakai ID model asli.

TUI meminta verifikasi sebelum `/cd`, `/dir`, atau `/workspace` membuka tujuan baru.
Lampiran clipboard, mention `@path` absolut, dan tool baca meminta izin untuk file di luar
workspace. Dialog menawarkan izin sekali, trust persisten per path, dan penolakan.
Path absolut pada awal pertanyaan dikenali dan path file hasil
paste diubah menjadi mention. Picker command meneruskan argumen `/cd`, `/dir`, dan `/workspace`
ke dialog tujuan. Uji terminal Linux mencakup dialog baca dan navigasi.
TUI menyediakan `/permissions` untuk memilih mode keputusan sesi. Mode otomatis
melewati pertanyaan pilihan, dengan opsi tambahan untuk menyetujui edit workspace
yang lolos kebijakan izin.

## Batch 13–15

- TUI menampilkan progres setiap subagent dalam satu baris per tugas paralel.
  `nonius exec` menampilkan progres di stderr dalam mode teks dan pada event
  `subagent_progress` dalam mode JSON.
- `nonius plugin marketplace preview` memverifikasi katalog HTTPS pada commit tetap.
  Gunakan `add --yes` setelah review dan `install --yes` untuk memasang plugin terpilih.
- Launcher AppContainer Windows memakai salinan privat dan memvalidasi perubahan sebelum
  menulis ke workspace. Jika penerapan gagal, file yang sudah berubah dipulihkan dari backup.
  Proses terbatas berjalan tanpa kapabilitas jaringan. Uji runtime Windows masih tercatat di [checklist](PLATFORMS.md#4-daftar-uji-manual-lintas-os-dijalankan-manusia).

## Perbaikan major audit deployment

- Resolver Cargo 3 menjaga preferensi MSRV yang dideklarasikan, sekarang Rust 1.90. Lockfile memakai
  `notify-types 2.2.0` bersama `notify 8.2.2`.
- Batch hasil tool disimpan secara atomik. Riwayat lama dengan hasil yang
  hilang dilengkapi saat membentuk request provider.
- Daftar dan resume sesi dibatasi ke workspace tersimpan. Sesi baru menyimpan
  mode Build, Plan, atau Plan-only di SQLite. Migrasi mempertahankan perilaku
  Build untuk sesi lama yang belum punya metadata mode.
- Gateway selesai setelah mengirim rencana baca-saja. Approval di CLI dapat
  dibatalkan dengan Ctrl+C tanpa menunggu Enter.
- Installer plugin memakai staging unik dan menerapkan ref Git atau versi npm
  yang ditentukan pengguna.
- Build dan 498 tes workspace lulus di Rust 1.89.0. `just check` lulus pada
  toolchain stable. Fixture PTY memverifikasi pembatalan approval dan pemulihan
  terminal. Ollama `qwen3:1.7b` menyelesaikan uji Plan-only. Workflow tool CLI
  belum tuntas dalam batas uji provider lokal.

## Verifikasi CircleCI

Workflow `main` di CircleCI lulus pada commit `a7d415e` untuk Linux, macOS Apple Silicon,
dan Windows x86_64 dengan Rust MSVC. Di Linux, suite `rust workspace` mencatat hasil tes
dalam JUnit dan menandai tes Landlock ABI 10 sebagai dilewati jika kernel runner
tidak mendukung ABI tersebut. Uji manual terminal, clipboard, dan layanan dengan
akun sungguhan tetap tercatat di [panduan lintas platform](PLATFORMS.md#4-daftar-uji-manual-lintas-os-dijalankan-manusia).
[Workflow CircleCI](https://app.circleci.com/workflow/c5288faf-d708-42e3-a786-2bd2865eacc2)

Installer pengguna `install.sh` dan `install.ps1` memakai enam target rilis
dan manifest `SHA256SUMS`. Pipeline draft dan job smoke test tersedia di
GitHub Actions. Build rilis, `just check`, dan tes workspace `--locked` lulus di Linux dengan
Rust 1.100.1 dan 530 tes. `just platforms` lulus untuk ketiga target yang
dicakup skrip kompilasi silang.
Suite installer lulus pada dash dan BusyBox ash di Linux, serta rootfs
Debian, Ubuntu, Fedora, dan Alpine. Uji pseudo-terminal mencakup prompt
melalui pipe dan pemulihan setelah Ctrl+C. GitHub Actions menolak memulai runner installer karena akun terkunci
oleh masalah billing. Uji native dan pra-rilis masih menunggu. Kedua endpoint
produksi mengembalikan 200 untuk GET dan HEAD, dengan byte yang cocok dengan
checksum pada halaman Download. One-liner POSIX melaporkan belum ada rilis
stabil dan keluar dengan kode 4. Kode Nonius dan installer berlisensi
[Apache 2.0](../LICENSE). Arsip rilis menyertakan salinan lisensi Nonius.
[Panduan instalasi](INSTALL.md) · [Verifikasi GitHub Actions](https://github.com/koff1ee/nonius/actions/runs/47969761456)

## Sudah diimplementasi (dengan tes)

Jumlah tes per area mencatat tahap pengembangan masing-masing. Total verifikasi
terbaru tercantum pada bagian Snapshot terverifikasi.

| Area | Lokasi | Isi | Tes |
|---|---|---|---|
| Tipe bersama | `crates/protocol` | `Op`, `Event`, `Approval`, `TokenUsage`, `NoniusError`, `Message` berbasis content blocks, `ChatRequest`, `StreamEvent`, `RunTool`/`StartMcp`/`ToolOutput`/`McpStartFinished` | 4 |
| Runtime sesi | `crates/runtime` | `spawn_session`, antrean input, `Interrupt`, `ApprovalBroker`, `EventSink`, antrean tool langsung dan start MCP | 9 |
| Katalog model | `crates/models` | `Catalog`, `ModelInfo`, `Catalog::from_config`, `estimate_tokens` (bobot tanda baca + media), `should_compact`, `cost_usd` | 6 |
| Provider LLM | `crates/provider` | trait streaming, mock, capabilities, registry, Anthropic Messages (termasuk dokumen inline), OpenAI-compatible termasuk text parts dalam `delta.content`, parser SSE, HTTP error mapping, retry, discovery daftar model + metadata & paginasi | 52 |
| Router model/provider | `crates/provider/src/router.rs`, `crates/config`, `crates/core`, TUI | resolusi ID model, adapter sesuai provider, penggunaan ulang adapter, rute yang konsisten untuk sesi baru, switch, resume, dan lampiran | 4 baru |
| Fallback provider | `crates/provider/src/fallback.rs`, `crates/config`, `crates/agent`, `crates/core`, CLI/TUI | daftar model cadangan, fallback sebelum event pertama, guard per tujuan, laporan perpindahan, dan usage per model | 7 baru |
| Prompt caching | `crates/provider/src/cache.rs`, adapter Anthropic dan OpenAI, `crates/config`, TUI | pengaturan per provider, cache otomatis Anthropic, statistik cache streaming, serta penghitung baca dan tulis di TUI | 5 baru |
| Retry provider | `crates/provider/src/retry.rs` | backoff, Retry-After, klasifikasi error, batal; termasuk dalam total tes provider | — |
| Session store | `crates/session` | migrasi v1-v4, SQLite CRUD, auto-judul sesi, pesan terstruktur, history/FTS5, usage/cost (sesi + workspace + rincian per model), cadangan anggaran, resume, ekspor JSON, penggantian riwayat atomik untuk compaction | 21 |
| Fondasi lintas OS | `crates/platform` | tipe OS/path/shell, direktori dari env, pemilihan dan quoting shell, deteksi terminal, parsing path drag-drop, antarmuka kill pohon proses, resolver executable/PATHEXT | 22 |
| Parser input | `crates/commands/src/builtin.rs` | klasifikasi task, permintaan shell `!cmd`, dan slash command bawaan | 1 |
| Indeks workspace | `crates/workspace/src/{file_index,mentions}.rs` | pencarian fuzzy path file, watcher, aturan mention, filter hidden, `.gitignore` dan `.noniusignore` | 6 |
| Konfigurasi | `crates/config` | lapisan TOML global/proyek, `.env`, environment proses, profil, provider/API key, validasi, paths, migrasi versi, opsi TUI, `[sandbox]`, `[mcp.servers]` stdio/HTTP, impor JSON `mcpServers`, `[[tools]]` custom tool, resolusi token, helper URL/header untuk OAuth, penulisan atomik `toml_edit` (`update`), JSON Schema (`schema`); model baru default mengaktifkan tools | 54 |
| Permission | `crates/permission` | policy evaluator, approval sekali/sesi/tolak, prompt, diff terbatas | 10 |
| Sandbox | `crates/sandbox` | Landlock Linux (ABI 1–3 ditolak default; ABI 4–9 TCP-only; ABI 10+ TCP+UDP), profil Seatbelt, AppContainer Windows, execpolicy | 15 |
| Tools | `crates/tools` | registry, read/write/edit, grep/glob, shell, apply_patch; path workspace, approval (dengan pratinjau diff), sandbox shell per OS, output terbatas, pembatalan, timeout, proses anak | 29 |
| Lampiran | `crates/attachments` | deteksi ekstensi, resize gambar, ekstraksi PDF/Word/Excel/CSV, batas ukuran, resolusi path mention (mengabaikan `@skill:`) | 10 |
| Prompt | `crates/prompt` | system prompt, instruksi proyek, skema tool, gaya jawaban, estimasi dan rencana compaction, tes snapshot | 13 |
| Agent loop | `crates/agent` | `TurnRunner` provider→tool→hasil, event, pembatalan, usage, build/plan, approval plan/tool, compaction persisten, lazy start dan dispatch tool MCP pada Build; pemanggilan tool langsung dan start MCP lewat picker; request provider wajib melewati outbound guard; hook `before_tool` deny, `after_tool` hasil, `on_message`/`session_start` | 21 |
| Subagent paralel | `crates/agent/src/{parallel,subagent}.rs`, `crates/tools/src/task.rs` | helper concurrency terbatas dan order-preserving, `SubagentManager`/`SubagentSpec`/`SubagentResult`, sesi terpisah, build/plan, worktree git opsional (detached, auto-bersih, path bila `keep_worktrees`), tool `task` dengan alias `tasks`/`parallel`/`subagents` dan `max_concurrency`, `AgentRunner::with_subagent_config` | 7 |
| MCP | `crates/mcp` | klien rmcp stdio + Streamable HTTP (tools/prompts/resources), konektor subprocess di bawah sandbox dan client HTTP in-process, dispatcher `DefaultConnector`, approval, manager siklus hidup/status, penamaan tool 64 karakter, render hasil terbatas, OAuth interaktif (store, listener loopback, login/logout, refresh) | 51 |
| Skills | `crates/skills` | frontmatter `SKILL.md` (subset YAML), 90 skill bawaan beserta aset, indeks global/proyek/plugin dengan precedence custom, warning skill rusak, muat isi on-demand, tool `skill`, `nonius skills list/load`, batas nonaktif dan ukuran | 15 |
| Custom tools | `crates/custom_tools` | parser `shlex` + validator subset JSON Schema, substitusi placeholder, runner dengan permission/sandbox/timeout/output/pembatalan, `CoreBuilder::tool_registry`, `nonius tools list` | 20 |
| Hooks | `crates/hooks` | payload event (`session_start`, `before_tool`, `after_tool`, `on_message`), matcher glob/`|`, runner shell dengan process group, batas output, timeout, deny `before_tool`, pelaporan kegagalan; `CoreHookObserver` di core | 10 |
| Custom commands | `crates/commands` | frontmatter `description`/`argument-hint`, indeks global/proyek dengan precedence, ekspansi `$ARGUMENTS`/`$1`–`$9`/`$0`, `Core::resolve_input`, varian `InputCommand::Tool`/`Skill`, `nonius commands list/load` | 8 |
| Marketplace | `crates/marketplace` | `marketplace.json` (array atau map), sumber git/npx/path + revisi, pencarian nama, metadata asal Git terverifikasi | 7 |
| Plugin | `crates/plugin` | manifest + validasi, loader skills/commands/MCP/hooks, `hook_bridge`, `load_all`, kenaikan path aman | 5 |
| Installer | `crates/installer` | install git/npx/path, lockfile `nonius.lock`, uninstall, approval sumber remote, resolusi `name@marketplace`, pemeriksaan pin HTTPS | 4 |
| Core | `crates/core` | pemuatan config, konstruksi provider, registry tools (termasuk custom), session runtime, SQLite, diagnostics clipboard/TUI/MCP (termasuk Warning HTTP), guard secret outbound, penyiapan lampiran mention dan daftar/resume sesi, OAuth HTTP, indeks skills, katalog invocable terpadu, ekspansi `@skill:`, resolusi command/tool/skill (`resolve_input`), pengawas hook (`CoreHookObserver`), pemuatan plugin otomatis dan penggabungan skills/commands/MCP/hook, orkestrasi setup provider (`provider_setup`) & reload router | 64 |
| Checkpoint | `crates/checkpoint`, `crates/tools`, `crates/core`, frontends CLI/TUI | shadow Git repo bare di luar workspace, snapshot penuh file non-ignore, undo/rewind pengguna, tool model `checkpoint` hanya save/list, snapshot otomatis sebelum mutating tool | 9 |
| Memori lintas sesi | `crates/memory`, `crates/permission`, `crates/agent`, `crates/prompt`, `crates/core`, CLI/TUI | SQLite per workspace, persetujuan penyimpanan, pemindaian credential, recall terbatas, daftar dan hapus catatan, dialog approval yang bisa digulir | 6 |
| Clipboard | `crates/clipboard` | native arboard, file/image/text paste, sanitasi dan burst normalizer, OSC 52 allowlist/fallback, pemetaan seleksi terminal dan resize PNG | 20 |
| Security | `crates/security`, `crates/session`, `crates/agent`, `crates/core` | pemindaian kredensial outbound, audit metadata tool, dan cadangan anggaran SQLite untuk sesi induk serta subagent | 9 tes baru |
| CLI | `frontends/cli` | `nonius` membuka TUI, `setup`, `provider add|list|test|remove`, `model list|default|remove`, `config --schema`, `export`, `diff`, `usage`, `resume [--search]`, `exec`, `config`, `auth`, dan subcommand administrasi | 21 |
| Exec | `frontends/exec` | `nonius-exec` dan `nonius exec` memakai runner bersama, prompt dari argumen atau stdin UTF-8, keluaran teks/JSON/stream-JSON | 4 |
| TUI | `frontends/tui` | terminal app, stream event sesi, chat ringkas, warna Markdown netral dengan path folder hijau dan file biru bergaris bawah, statusbar, scroll, spinner, editor multiline, riwayat input, picker `/` terpadu (command/tool/MCP/skill) dan `@` (file/skill), modal konsisten, picker approval (allow once/session/deny), progress tool abu-abu yang bisa expand/collapse, picker model/sesi dengan filter, dialog `/provider` & `/model → Add model…`, `/compact`, `/usage`/`/cost`, `/export`, `/diff`, resume riwayat, paste/copy, seleksi mouse, lampiran gambar/dokumen, pintasan kirim prompt yang dapat diubah, dan `/doctor` | 72 |
| LSP dan Git | `crates/lsp`, `crates/git`, CLI | diagnostik/simbol, tool LSP opsional melalui sandbox, status/branch/commit/PR | 1 |
| Kredensial dan log | `crates/auth`, `crates/logging` | keyring OS, OAuth device flow, tracing dengan redaksi ke stderr | 5 |
| Server dan integrasi IDE | `frontends/server`, `crates/acp` | WebSocket bearer-auth + E2E tes, stream Op/Event, ACP stdio dengan pembatalan dan approval + E2E tes, serta parity `/provider`, `/model`, `/compact` | 6 |
| Gateway | `frontends/gateway` | Telegram Bot API dan Discord REST, allowlist, mode Plan, serta parity `/provider`, `/model`, `/compact` | 5 |
| Wiring | root `Cargo.toml`, tiap `Cargo.toml` | workspace deps, lint, dependensi antar-lapisan | — |
| Infrastruktur | `.circleci/config.yml`, `.circleci/test-suites.yml`, `.github/workflows/ci.yml`, `justfile`, `scripts/` | CircleCI Linux, macOS, dan Windows, serta cek kompilasi lintas target | — |
| Dokumentasi lintas OS | `docs/PLATFORMS.md`, `docs/KEYBINDINGS.md` | desain dan panduan uji lintas OS | — |

Pada tahap penambahan input stdin dan pintasan kirim prompt TUI, **480 tes** lulus di Linux.
`just check` (fmt, clippy `-D warnings`, dan tes workspace) lulus dengan Rust 1.100.1.
Security menambah sembilan tes untuk konfigurasi, pemindaian kredensial, audit paralel,
penolakan tool saat audit gagal, dan pembatasan biaya pada resume, subagent, serta fallback.
Prompt caching menambah lima tes untuk opt-in per provider, payload Anthropic, deduplikasi
statistik kumulatif, penghitungan token cache OpenAI, dan tampilan baca/tulis cache di TUI.
Fallback menambah tujuh tes untuk validasi daftar, urutan dan kelayakan cadangan,
pemeriksaan outbound, keputusan saat stream terputus sebelum atau setelah event pertama,
pembatalan, dan penyimpanan penggunaan model yang merespons.
Router menambah empat tes yang mencakup pilihan provider saat `NONIUS_MODEL` diganti, resolusi
ID versi, penggunaan ulang adapter, validasi provider tambahan saat dipilih, serta konsistensi
model antara pergantian sesi, resume, dan request provider.
Fase 4.3 menambah enam tes yang mencakup recall setelah sesi dan Core baru, persetujuan,
penolakan dan pembatalan, isolasi workspace, penghapusan catatan, batas penyimpanan,
deduplikasi penulisan bersamaan, penolakan pola kredensial, dan gulir dialog persetujuan TUI.
`just platforms` lulus untuk ketiga target yang dikonfigurasi. `nonius-memory` dan `nonius-provider`
dikecualikan dari cross-check karena dependensi C. Hasil tes native dicatat di bagian Verifikasi CircleCI.
Hooks 3.4 menambah 10 tes `nonius-hooks` (dispatch, matcher glob, deny `before_tool`, timeout,
payload, pelaporan kegagalan) dan custom command menambah 7 tes `nonius-commands` (frontmatter,
precedence global/proyek, ekspansi placeholder, error argumen). Dua tes core dan satu tes
agent menutup integrasi 3.4. Fase 3.5 menambah 7 tes marketplace (format array/map, sumber,
pencarian), 5 tes plugin (manifest, loader skills/commands/MCP/hook, traversal, `load_all`),
3 tes installer (path lokal, lockfile, uninstall, approval remote), dan 1 tes core (plugin
menyuntikkan skill/command ke builder); `nonius plugin` dan `nonius plugin marketplace` juga
berhasil diuji end-to-end dengan fixture lokal dan marketplace.
Fase 4.1 awalnya menambah 10 tes: 5 tes integrasi `nonius-checkpoint` (undo/rewind, resolve id/prefix/indeks,
no-op, CRLF/BOM/exec/symlink, nama newline + `.git` bersarang), 4 unit `nonius-tools` untuk tool
`checkpoint` kini membatasi tool model ke save/list dan menolak undo/rewind; serta 1 tes integrasi `nonius-core`
(tool `write` otomatis ter-checkpoint, `/undo` kembali ke v1, `/rewind` ke checkpoint lama). Shadow
repo berada di `<NONIUS_HOME>/checkpoints/<hash>/repo`; `git` wajib, file `.gitignore` tidak dikelola, dan
undo/rewind menghapus file untracked yang tidak di-ignore.
Fase 4.2 menambah 7 tes: 4 unit `nonius-agent` pada `parallel` (batas konkurrens dan urutan hasil,
urutan saat satu task gagal, helper `run_parallel_values`, dan validasi 0/65) serta 3 unit
`nonius-tools` pada tool `task` (parse `tasks`, alias `parallel` + item string, dan validation
empty/list/mode). Implementasinya juga menambahkan `AgentRunner::with_subagent_config`, mencegah
subagent memakai tool `task` lagi, dan memperbaiki override worktree per-task agar `worktree: false`
tidak tertimpa `worktree: true` level batch. Test `interrupt_cancels_provider_stream` sebelumnya
menggantung karena `WaitingProvider` mendeklarasikan capabilitas text-only padahal `AgentRunner`
selalu menambahkan tool `task`; capabilitas `WaitingProvider` kini mencakup tools, sehingga tes
lulus dalam ~0,01 detik. Batch 13 menambah tes alur tool `task` pada turn induk dengan
provider mock dan event progres anak. Pengujian subagent dengan provider live dan
worktree masih menunggu.
MCP 3.1a menambah 22 tes `nonius-mcp`, 5 tes resolver platform, 4 tes config, 1 tes policy tool,
4 tes integrasi agent, dan 3 tes core; total bertambah 39 dari 248. MCP 3.1b menambah 21 tes:
9 tes config (URL/header/token/redaksi), 11 tes `nonius-mcp` (transport HTTP, dispatcher, timeout start),
dan 1 tes core (doctor HTTP).
MCP 3.1c menambah 19 tes: 16 di `oauth` (alur discovery/DCR/PKCE/token, callback loopback, guard
refresh dan redaksi, batasan URL, permission file, serta logout) dan 1 tes masing-masing di config,
core, dan CLI.
MCP 3.2 menambah 24 tes: 14 `nonius-skills` (frontmatter/index + integrasi), 2 prompt, 6 tool, 1 core,
dan 1 CLI. `nonius skills list/load` dan tool `skill` sudah terhubung ke indeks global/proyek.
Custom tools 3.3 menambah 6 tes: 3 tes config (`[[tools]]`, duplikat, field invalid), 1 tes core
(registry custom tool), 1 tes integrasi agent (custom tool lewat approval lalu menulis file), dan 1 tes
`nonius-custom_tools` (sandbox menolak tulis di luar workspace).
`just platforms` juga lulus untuk Windows GNU dan dua target macOS dari Linux.
Implementasi tool, permission, dan sandbox (roadmap 1.3 dan 1.4) lulus tes lokal.
`just platforms` memeriksa Windows GNU dan dua target macOS dari Linux. Pemeriksaan silang
mengecualikan provider, session, dan crate yang bergantung padanya karena backend TLS dan
SQLite bundled memerlukan compiler C untuk target. Tes integrasi roadmap 1.8 mencakup penulisan
file sungguhan dengan provider mock dan approval runtime.

## Modul yang dilengkapi

Kompatibilitas Hermes mendukung 22 nama target tahap awal: 12 alias registry (`read_file`,
`write_file`, `patch`, `search_files`, `execute_code`, `terminal`, `clarify`, `skills_list`,
`skill_view`, `todo_list`, `web_extract`, `process_manage`), alias agent `delegate_task`, `session_search` FTS5,
`vision_analyze`, `cronjob_manage`, `terminal_session`, tool native `memory` dan `web_search` bila terkonfigurasi, serta `image_generate`/`text_to_speech` sebagai alias MCP dinamis dan `video_analyze` lokal. Alias registry
tetap melewati permission, approval, dan sandbox Nonius. `vision_analyze` membaca gambar dalam
workspace lalu memanggil model vision aktif; URL eksternal dan crop belum didukung. `cronjob_manage`
menyimpan ekspresi lima kolom UTC dalam `.nonius/cron/jobs.json`, meminta approval shell saat job dibuat,
dan menjalankan command lewat sandbox selama proses Nonius hidup. Job aktif dilanjutkan saat Nonius dibuka
kembali; scheduler berhenti saat proses Nonius ditutup. `terminal_session` menyediakan start/read/write/wait/stop/list, dengan approval untuk start/input dan session ID terikat ke workspace. `process_manage` memetakan list/poll/log/wait/kill/write ke sesi tersebut; `wait` menerima batas 1–300000 ms. `video_analyze` butuh FFmpeg, menerima video lokal maks. 100 MiB, dan menganalisis hingga enam frame dengan model vision. `nonius mcp preset media` memakai ElevenCreative OAuth; alias media hanya tersedia bila server menyediakan tool yang cocok. Batas tersisa: desktop GUI, URL video, dan pemetaan konten image/audio MCP menjadi lampiran Nonius; verifikasi runtime native macOS/Windows juga belum dilakukan. Lihat ROADMAP 3.7.

Sesi Antigravity yang terputus dilanjutkan: tool `ask_question` kini mengirim
pertanyaan pilihan ganda melalui runtime ke dialog TUI. Pengguna dapat memilih
opsi, mengetik jawaban sendiri, atau membatalkan pertanyaan. Jalur TUI ini
memakai `QuestionResponse` agar agent menerima hasil dan melanjutkan turn.
Picker `@` kini menampilkan status pencarian selama indeks file berjalan.
Binary release lokal diperbarui agar perbaikan picker yang sudah ada terpakai.
TUI kini menyediakan `/mcp`, `/plugins`, `/tools`, `/skills`, `/commands`,
dan `/memory` untuk melihat inventaris konfigurasi dan workspace.
`nonius mcp import <path>` menambahkan format `mcpServers` JSON ke `nonius.toml`
setelah validasi, dan picker Core kini mencantumkan tool `task`.

Adapter Gemini dan Ollama terhubung ke router. Tool `todo`, `read_media`, `web_fetch`,
dan `web_search` terdaftar melalui Core. CLI menyediakan `nonius setup`, `nonius resume`,
dan `nonius update`. Operasi clipboard TUI memakai modul `clipboard_bridge`.
Tool workspace juga menyediakan `analyze_data_stats` untuk statistik CSV,
`read_config` untuk YAML/TOML/JSON, dan `parse_markdown` untuk ekstraksi teks Markdown.
Tool baca meminta izin sebelum membuka path absolut di luar workspace. Tool edit dan patch tetap
dibatasi ke workspace aktif.

## Celah yang sudah diketahui

- OAuth device flow untuk provider memakai token bearer dan menyimpan masa berlaku. Jalankan login
  ulang setelah token kedaluwarsa. Uji layanan OAuth, keyring desktop, Telegram, dan Discord dengan
  akun sungguhan masih perlu dilakukan.
- ACP mendukung prompt teks di workspace proses. Setup server MCP tetap memakai konfigurasi Nonius.
  Gateway menerima perintah teks dalam mode Plan. [Panduan integrasi](CONFIG.md#integrasi-fase-46-dan-47)

- Core merakit adapter Anthropic, OpenAI-compatible, Gemini, dan Ollama dari konfigurasi. Model
  atau provider yang tidak tersedia menghasilkan error sebelum sesi dimulai.
- Retry mencakup request sampai respons HTTP berhasil diterima; error yang terjadi setelah SSE mulai dikirim diteruskan ke stream dan tidak memulai ulang respons parsial.
- `NoniusError` belum punya varian `Io`/`Parse`; tambahkan bila diperlukan.
- `estimate_tokens` hanya heuristik; ganti/pelengkap dengan hitungan token dari provider bila tersedia.
- Retry belum memakai jitter (sengaja, deterministik); pertimbangkan bila ada banyak klien paralel.
- `parse_retry_after` hanya format detik (bukan tanggal HTTP).
- Format manifest plugin/marketplace kini diimplementasikan sesuai `docs/EXTENSIONS.md` (3.5); tetap perlu
  diselaraskan dengan spesifikasi Claude terbaru dan uji native platform.
- Cakupan CircleCI native macOS memakai Apple Silicon. Compile-check macOS Intel dan Windows GNU
  tetap tersedia dari Linux lewat `just platforms` untuk crate yang tercakup oleh skrip.
- Copy/paste TUI kini diimplementasikan lokal; angka burst (10 ms / 3 karakter) hanya titik awal dan harus diukur di Windows asli.
  Perilaku `Ctrl+V` di Windows Terminal/konsol legacy, OSC 52 di tmux, dan seluruh checklist manual **belum diverifikasi**.
- Tes otomatis untuk subtugas 2.3a–f tersedia. Uji manual 2.3g masih menunggu.
- TUI 2.2 menyediakan editor multiline (Enter mengirim, Shift+Enter atau Alt+Enter menambah baris secara bawaan), riwayat, picker fuzzy `@` yang menghormati
  `.gitignore`, `/help`/`/clear`/`/exit`, dan `!cmd` yang meminta agent menjalankan shell tool melalui approval/sandbox. Parsing
  perintah berada di `commands`, mention/index di `workspace`, dan frontend tidak mengeksekusi proses secara langsung.
  Copy/paste diimplementasikan pada 2.3. Uji interaksi terminal dan clipboard dicatat pada checklist manual.
- 2.4 lampiran sudah terhubung ke TUI: mention `@path` gambar/PDF/office/CSV disiapkan lewat `attachments`, sedangkan file teks/kode
  tetap dibaca agent lewat tool. Ekstensi kustom juga diterima sebagai referensi file, termasuk saat paste clipboard; path
  dengan spasi atau tanda baca dikutip agar mention tetap utuh. `/attachments` dan `Alt+A` mengelola file dan gambar di draf.
  Jika izin satu file eksternal ditolak, Nonius melewati file itu dan memproses sisa prompt. PDF dikirim inline hanya bila model **dan** provider mendukung; jika tidak, teks hasil ekstraksi
  yang dikirim. Riwayat sesi dapat menyimpan blok `Document`; resume dengan model/provider tanpa dukungan dokumen akan ditolak
  adapter (mis. OpenAI-compatible), jadi pilih model yang kompatibel atau mulai sesi baru.
- 2.5 dialog sudah tersedia: approval menampilkan diff dari `write`/`edit`/`apply_patch`, `/model` mengganti runner untuk sesi
  aktif (tidak menulis config global), dan `/resume` memuat sesi tersimpan beserta riwayatnya. Uji manual lintas OS dan
  interaksi terminal nyata belum dilakukan.
- Statusbar menampilkan perkiraan sisa konteks. `/context` memerinci riwayat, draf,
  skill, dan lampiran. Picker model menampilkan dan menyaring kemampuan model.
- `/symbols` mencari lokasi deklarasi dan kemunculan identifier lintas root Git yang dipilih.
- Review diff TUI mendukung pemilihan hunk untuk `write`, `edit`, dan pembaruan file lewat `apply_patch`.
  `/fork` menyalin riwayat sampai pesan yang dipilih. `/import` membuka hasil ekspor Nonius sebagai sesi
  baru di workspace aktif. Kedua fitur membuat ID sesi lokal baru.
- Picker `/cd`, `/dir`, dan `/workspace` dapat membuka direktori bertingkat. Memilih tujuan memakai verifikasi yang sama dengan path ketikan.
- Uji PTY Linux mencakup kutip dalam nama file, penghapusan satu lampiran,
  penolakan file eksternal, dan navigasi direktori bertingkat hingga dialog izin.
- `nonius mcp import <path>` mengimpor `mcpServers` JSON ke `nonius.toml`; entri bernama sama ditolak, dan hasil divalidasi sebelum tulis. Env dan header dari sumber disalin apa adanya.
- MCP 3.1a mendukung transport stdio, 3.1b menambahkan Streamable HTTP untuk server remote, dan 3.1c
  menambahkan OAuth interaktif via `nonius mcp login/logout`. OAuth menerima client publik pra-terdaftar
  dengan keyring OS. Server DCR memakai penyimpanan privat, tanpa keyring OS, dan belum diuji native Windows/macOS. Impor hanya mendukung bentuk
  `mcpServers` dengan field command/args/env/cwd atau type/url/headers; field klien lain ditolak.
- Server MCP dijalankan lazy hanya pada mode Build, dengan approval sekali dan tanpa retry otomatis; `nonius doctor`
  memeriksa command/cwd atau URL/header/keberadaan token, bukan handshake protokol.
- Skill dimuat dari direktori global, proyek, serta plugin terpasang. Plugin dapat
  dipasang lewat katalog lokal atau marketplace Git dengan pin commit. Skill dapat dipanggil
  dari TUI lewat `/nama-skill` atau `@skill:nama`. Skill proyek dianggap
  instruksi pengguna dan tetap perlu ditinjau bila berasal dari repo pihak ketiga. Skill rusak dilewati sebagai warning
  (tidak menggagalkan sesi); `disable-model-invocation`
  menyembunyikan skill dari model/tool tetapi masih muncul di `nonius skills list`.
- Pada `sandbox.policy = "workspace-write"` Landlock membatasi jaringan sesuai ABI kernel (ABI 1–3 ditolak default kecuali `NONIUS_ALLOW_LANDLOCK_NO_NETWORK=1`; ABI 4–9 hanya membatasi TCP, UDP tidak dibatasi; ABI 10+ membatasi TCP+UDP), sehingga server berbasis `npx -y` yang perlu
  mengunduh paket memerlukan `policy = "full"` (atau paket yang sudah terpasang).
- Tes resolver PATHEXT berjalan lintas OS. Tes MCP untuk penghentian proses turunan berjalan pada
  Unix. Penghentian proses dari terminal Windows tetap tercatat pada checklist manual.
- Scanner security memeriksa pola kredensial, nilai yang diketahui dari konfigurasi, dan teks mentah yang terlihat pada lampiran.
  Hasil tool masih dapat tersimpan di riwayat lokal ketika request disaring. Batas biaya menggunakan perkiraan
  dan cadangan untuk usage yang belum dilaporkan.
- `nonius doctor` melaporkan backend sandbox dan menjalankan probe AppContainer pada Windows. Penerapan kebijakan pada setiap proses tetap diperiksa saat launcher dijalankan.
- Compaction sudah memanggil provider melalui outbound guard, mempertahankan pasangan tool call/result, dan
  mengganti riwayat secara atomik; estimasi token tetap heuristik.
- macOS memakai Seatbelt melalui `sandbox-exec` yang deprecated. Windows memakai AppContainer dan Job Object serta tetap meminta approval shell.
- `scripts/check_platforms.sh` mengecualikan crate dengan dependensi C (rusqlite) dan dependennya; perbarui daftar `EXCLUDE` saat menambah crate serupa.

- `nonius mcp test <server>` menampilkan hasil handshake, metode autentikasi, dan daftar tool.
- Pertanyaan `ask_question` tersedia pada form ACP dan gateway Telegram/Discord. Gateway tetap membatasi tool Plan pada klarifikasi.

## Remediasi audit — 13 Des 2026

- Tool model `checkpoint` hanya menyediakan `save` dan `list`; `undo`/`rewind` dari model ditolak. Command pengguna tetap dapat memulihkan workspace dan masih dapat menghapus file untracked.
- Konfigurasi proyek digabung otomatis tanpa environment trust flag. Tool/MCP tetap memakai permission dan sandbox Nonius; environment child process memakai allowlist tanpa mewarisi API key.
- Default live eval memakai `nous/upstage/solar-mini4:free`. Keempat eval live lulus terhadap 9router lokal: discovery/tool-calling, compaction, fallback, dan Anthropic proxy.
- `cargo audit` memindai 596 dependency: tidak ada kerentanan dengan perbaikan tersedia; 5 advisory menandai dependency tidak terpelihara tanpa versi perbaikan (`chrono`, `ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`).
- `just check` lulus di Linux. Empat live eval dilewati oleh suite biasa dan dijalankan terpisah. `just platforms` sebelumnya lulus compile-check Windows GNU, macOS ARM64, dan macOS x86_64; crate backend C dan dependennya dikecualikan.
- Remediasi lanjutan: hook memakai sandbox policy dan environment allowlist; tool MCP HTTP meminta approval jaringan satu kali per pemanggilan; akses file workspace memakai capability directory untuk menutup race symlink saat buka/tulis; `/undo` dan `/rewind` menampilkan preview lalu memerlukan command konfirmasi eksplisit.
- Masih perlu verifikasi lintas platform: runtime native Windows/macOS dan checklist terminal/clipboard. MCP HTTP berjalan di proses Nonius; sandbox OS tidak membungkus koneksi startup/discovery.
- Audit portabilitas 13 Des 2026: installer POSIX/PowerShell mencakup Linux, macOS, WSL, shell Windows POSIX, arsitektur x86_64/ARM64, dan verifikasi SHA-256. Ekstraksi paket plugin npm kini memakai `flate2`/`tar`, tanpa utilitas sistem `tar`. `just platforms` lulus untuk Linux GNU x86_64/aarch64, macOS x86_64/aarch64, dan Windows MSVC x86_64/aarch64; backend C beserta dependennya dikecualikan. `just check` lulus di Linux; empat live eval dilewati. `sh -n install.sh` lulus; Bats dan PowerShell tidak tersedia lokal. Release workflow membangun enam artefak. CI runtime native dan smoke test installer macOS/Windows tetap menunggu.
