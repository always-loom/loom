# Arsitektur & arah dependensi

Lapisan (atas bergantung ke bawah, tidak boleh sebaliknya):

1. frontends/*            cli, tui, exec, server, gateway
2. core                   fasad perakit
3. runtime, agent         runtime: antrean Op/Event, pembatalan, approval
                          agent: loop, subagent, mode (mengimplementasi TurnRunner)
4. orkestrasi             commands, hooks, plugin, marketplace, installer,
                          checkpoint, memory, git, lsp, acp
5. kemampuan              tools, mcp, skills, custom_tools, attachments,
                          provider, models, prompt, session, permission, sandbox
6. fondasi                protocol, config, auth, workspace, logging, security,
                          clipboard, platform

Aturan:
- `protocol` tidak bergantung ke crate nonius lain.
- Frontend mengakses runtime aplikasi melalui `core`. CLI dan binary `nonius-exec` memakai
  adapter prompt dan keluaran yang sama di `frontends/exec`.
- Binary `nonius` dan `nonius-tui` memakai entry point TUI yang sama di `frontends/tui`.
- UI-agnostik: logika (diff, paste, mention) di crate, tampilan di frontend.
- `platform` tidak bergantung ke crate nonius lain. Kode spesifik OS hanya di `platform` atau di balik trait dengan
  implementasi untuk Linux, macOS, dan Windows; logika murni menerima `Os`/`PathStyle`/`ShellKind` sebagai parameter
  agar bisa diuji di Linux (lihat `docs/PLATFORMS.md`).
- Semua tool call lewat `permission` dan `sandbox`; semua jalur keluar ke
  LLM melewati `security` (deteksi secret).
- `permission` memakai `protocol::Approval` dan tidak bergantung pada `runtime`; agent loop meneruskan
  keputusan `ApprovalBroker` ke `PermissionManager`. Launcher sandbox berada di `sandbox`, bukan frontend.
- Agent memeriksa referensi lampiran eksternal lewat resolver baca tool sebelum membaca isi file.
  TUI memakai broker approval untuk file dan meminta verifikasi navigasi sebelum Core memuat proyek tujuan.
  `permission::path_trust` menyimpan izin baca file dan izin navigasi pada direktori data Nonius.
- `memory` menyediakan tool melalui kontrak `tools` dan menyimpan catatan di SQLite. `agent` memuat
  recall, `prompt` merender teksnya sebagai data latar, dan `core` menyediakan perintah pengelolaan untuk CLI.
- Router di `provider` menghubungkan katalog `models` ke adapter dalam registry. `core` memakai rute
  yang sama untuk membuat dan membuka kembali sesi, serta menyediakan kapabilitas sesi untuk frontend.
- `provider/fallback` memilih rute cadangan yang dikonfigurasi untuk setiap request. `agent` memberikan
  guard outbound, mencatat penggunaan berdasarkan model yang merespons, dan memancarkan
  `Event::ProviderFallback` untuk frontend.
- `provider/discovery` mengambil daftar serta metadata model sesuai protokol provider.
  Discovery mengikuti paginasi hingga sepuluh halaman dan menyediakan metadata kemampuan untuk picker model.
- `config/update` merencanakan perubahan TOML secara in-memory dengan `toml_edit`, memvalidasi lewat
  `ConfigLoader::load_with_overrides`, lalu menulis secara atomik (`write_atomic`).
- `Core::add_provider` dan `Core::add_model_from_provider` memuat ulang config dan `ModelRouter` di
  memori; komponen lain (tools, MCP, hooks) tidak dirakit ulang.
- Setup TUI dapat menulis beberapa model sekaligus lewat satu perubahan config. Model yang ID
  remotenya sudah dimiliki provider lain memakai ID lokal `provider::model`; request ke adapter
  tetap memakai ID remote tanpa prefiks. Picker model mengurutkan dan menampilkan nama provider.
- Deteksi model di TUI berjalan di `tokio::spawn` dan mengirim hasilnya lewat channel dengan `request_id`;
  hasil dari permintaan yang sudah usang diabaikan.
- `security` menjalankan pemindaian request dan menyediakan audit tool berbasis metadata.
  `agent` memicu audit dan memeriksa anggaran sebelum setiap pengiriman ke adapter.
  `session` mencadangkan perkiraan biaya dalam transaksi SQLite dan memasukkan subagent
  ke anggaran sesi induknya.

- LSP menjalankan server bahasa melalui stdio. Tool agen meminta izin eksekusi dan memakai
  launcher sandbox. Auth melengkapi kredensial dari keyring sebelum Core membuat router provider.
  Watcher menandai indeks workspace untuk dipindai saat ada pencarian berikutnya.
- Server dan ACP menerjemahkan input menjadi `Op` dan mengalirkan `Event` dari Core. Gateway
  memakai sesi Plan per pesan yang lolos allowlist channel dan pengguna.

Kontrak pemanggilan langsung:
- `core::invocables` menggabungkan command kustom, built-in, tool, MCP, dan skill menjadi satu
  katalog (`Invocable`); frontend menambah presentasi sendiri (mis. command khusus TUI) tanpa
  mengubah katalog. Discovery tetap di Core, sedangkan pemilihan dan penyisipan teks di frontend.
- `Op::RunTool` menjalankan satu tool tanpa model melalui `AgentRunner::run_tool`, sehingga
  permission, sandbox, approval, hook, dan audit tetap berlaku; hasilnya keluar sebagai
  `Event::ToolOutput` lalu `Event::ToolCallEnd`.
- `Op::StartMcp` menyalakan server MCP yang dikonfigurasi dan diakhiri
  `Event::McpStartFinished { ok }`; TUI memakainya sekali saat picker `/` pertama dibuka agar
  daftar tool MCP lengkap.
- Skill dipanggil lewat `/nama-skill` atau `@skill:nama`; Core mengubahnya menjadi prompt berisi
  body skill (`expand_skill_mentions`) sebelum mention file diproses.

Kontrak core <-> frontend (crate `runtime`):
- `spawn_session(runner) -> SessionHandle`
- `handle.submit(Op)` masuk; `handle.subscribe()` -> aliran `Event` keluar
- Pembatalan: `Op::Interrupt` membatalkan `TurnContext.cancel`; teruskan token itu
  ke stream LLM, tool shell, dan subagent.
- Approval: tool memanggil `ctx.approvals.request(...)`; frontend menjawab dengan
  `Op::ApprovalDecision`.
- Pertanyaan pilihan memakai `Event::QuestionRequested` dan `Op::QuestionResponse`.
  TUI, form ACP yang didukung IDE, serta jawaban Telegram/Discord meneruskan respons ke broker runtime.
- `SubagentManager::for_turn` meneruskan ID, deskripsi singkat, status, dan nama tool anak
  melalui `Event::SubagentProgress`. TUI memperbarui satu baris aktivitas per tugas dan exec
  mengirim progres ke stderr atau event JSON.
- `core::session_transfer` mengelola fork dan impor sesi, sedangkan `core::context_meter`
  menghitung perkiraan konteks sebelum prompt dikirim. Pencarian simbol leksikal berada di
  `workspace::symbol_search` dan review hunk memakai kontrak diff pada permission.
- `installer::marketplace` memverifikasi blob katalog dan commit plugin dari sumber HTTPS
  berpinned. `marketplace::MarketplaceIndex` menyimpan metadata asal katalog.
- Launcher Windows di `sandbox::windows` menjalankan AppContainer melalui worker executable Nonius.
  `windows_stage` menyalin workspace ke staging privat dan memvalidasi perubahan sebelum ekspor.
  Frontend memanggil entry point worker yang diekspor Core sebelum memproses argumen aplikasi.
