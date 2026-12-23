# Design: selector invokasi `/` dan `@` untuk command, skill, tool, dan MCP

Tanggal: 2026-12-10
Status: disetujui pemilik proyek (2026-12-10)

## 1. Intent dan alasan

Saat ini `/` hanya membuka autocomplete nama slash command (built-in, custom, dan
command khusus TUI), tanpa keterangan. Tool, MCP, skill, dan custom tool tidak bisa
dipanggil langsung oleh pengguna. `@` hanya memilih file workspace.

Pemilik proyek ingin satu permukaan invokasi yang jelas:

- `/` menampilkan daftar datar (tanpa kategori) berisi nama, description, dan
  argument hint. Sumbernya: command built-in, command TUI, custom command
  (global/proyek/plugin), tool bawaan, custom tool `[[tools]]`, dan tool MCP.
- `@` menampilkan file workspace **dan** skill dalam satu daftar.
- Skill dapat dipanggil lewat `/` maupun `@skill:<nama>`.
- Memanggil tool lewat `/` harus benar-benar mengeksekusi tool, bukan menyuruh
  model memanggilnya. Pemilik memilih pendekatan ini (Opsi B pada diskusi).

Plugin tidak punya entitas yang bisa dipanggil sendiri. Dukungan plugin berarti
command, skill, dan server MCP yang dibawa plugin ikut muncul di selector. Hook
tidak bisa dipanggil.

## 2. Goals

1. `/` dan `@` membuka picker dengan description dan argument hint.
2. `/tool ...` mengeksekusi tool langsung, deterministik, tanpa round-trip model.
3. `@skill:<nama>` menyisipkan isi skill ke prompt; skill juga muncul di `/`.
4. Tool MCP dapat dipanggil lewat `/` setelah server berjalan.
5. Permission, sandbox, approval, hook, dan audit tetap berlaku untuk pemanggilan
   langsung.
6. Logika discovery dan parsing tetap di crate; TUI hanya menampilkan.

## 3. Non-goals

- Tidak ada kategori/heading di picker (permintaan eksplisit).
- Tidak ada pemanggilan hook atau plugin sebagai entitas.
- Tidak ada eksekusi tool lewat model ("agent-mediated").
- Hasil tool langsung tidak ditambahkan ke riwayat percakapan sesi (lihat §7.5).
- Tidak ada parser YAML baru; frontmatter skill/command yang ada dipakai apa adanya.
- Server WebSocket, ACP, dan gateway tidak diperluas pada pekerjaan ini; `Op` baru
  hanya dipakai TUI dan REPL CLI. Transport lain tetap memakai input teks.
- Tool `task` milik agent tidak muncul di `/` dan tidak bisa dipanggil langsung:
  tool itu primitif orkestrasi subagent yang bergantung pada konteks prompt dan
  `SubagentManager` milik `AgentRunner`, bukan tool registry `Core`.

## 4. Constraints

- Lapisan: `protocol` tidak bergantung crate nonius lain; frontend memanggil `core`,
  `runtime`, dan `protocol`, bukan crate kemampuan.
- `Op` dan `Event` adalah kontrak (prompt.md §5). Perubahan aditif dicatat di
  `docs/DESIGN_DECISIONS.md`.
- Semua eksekusi tool melewati `permission` + `sandbox`; MCP start butuh approval
  pertama kali (prompt.md §10).
- Tidak ada `cfg` OS, tidak ada `unwrap()` baru di kode non-tes.
- Lintas platform: perubahan murni logika; tidak ada kode spesifik OS.

## 5. Pendekatan yang dipertimbangkan

### A. Agent-mediated (ditolak)

`/read x` diubah menjadi prompt "gunakan tool read dengan argumen ...". Tidak ada
perubahan protokol, tetapi butuh round-trip model, biaya token, dan hasil bergantung
pada model. Tidak memenuhi makna "memanggil tool".

### B. Eksekusi langsung lewat runtime (dipilih)

Tambah `Op::RunTool`; runtime meneruskannya ke `TurnRunner::run_tool`, yang memakai
`ToolContext` yang sudah ada (permission, sandbox, approval, hook, audit). Hasil
dikirim sebagai `Event::ToolOutput`. Deterministik dan tanpa biaya model.

Konsekuensi: kontrak `protocol`, `runtime`, dan `agent` berubah (aditif).

### C. Eksekusi di TUI langsung ke `Core` (ditolak)

TUI memanggil `Core::invoke_tool`. Ini menduplikasi approval broker, hook, audit,
dan lifecycle MCP di frontend; melanggar aturan "logika di crate, frontend
menampilkan".

## 6. Desain discovery di `core`

Modul baru `crates/core/src/invocables.rs` (bukan crate baru). Tipe:

```rust
pub struct Invocable {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub kind: InvocableKind, // internal untuk routing; tidak ditampilkan
}

pub enum InvocableKind { Builtin, Custom, Skill, Tool, Mcp }
```

`Core::invocables(&self) -> Vec<Invocable>` menggabungkan, tanpa melakukan I/O baru:

| Sumber | Field | Catatan |
|---|---|---|
| `nonius_commands::builtin::BUILTIN_COMMANDS` | name, description | tabel baru di crate `commands` |
| `self.commands` (`CommandIndex`) | name, description, argument_hint | global/proyek/plugin sudah digabung saat build |
| `self.tools.definitions()` | name, description, hint dari schema | termasuk custom tool `[[tools]]` dan checkpoint; tool `task` milik agent tidak termasuk (lihat §3) |
| `self.mcp.definitions()` | name, description, hint dari schema | hanya server yang `Running` |
| `self.skills.available()` | name, description | skill `disable-model-invocation` disembunyikan |

Urutan dedupe berdasarkan nama (yang pertama menang):
`Custom → Builtin → Tool → Mcp → Skill`. Urutan ini mencerminkan precedence
invokasi, sehingga baris yang tampil adalah entitas yang benar-benar akan berjalan
(lihat §7.4).

- Skill yang namanya bentrok tetap bisa dipanggil lewat `@skill:<nama>`.
- Command khusus TUI (`copy`, `doctor`, `model`, `models`, `paste-image`, `resume`,
  `save-copy`, `sessions`) bukan milik `core`; TUI menyimpannya sebagai tabel
  `(nama, deskripsi)` (menggantikan `TUI_COMMAND_NAMES`), menambahkannya ke daftar,
  dan memeriksanya lebih dulu saat submit (lihat §8.4). Command TUI tidak punya
  argument hint. Saat digabung, entri TUI menggantikan entri core non-Custom dengan
  nama sama; Custom tetap menang sesuai precedence §8.4.

### 6.1 Argument hint dari schema

Helper murni di `core` (diuji unit):

- `required` berisi satu properti `string` → `<nama-properti>`.
- `required` lebih dari satu → `<a> <b>`.
- tidak ada `required` → `[json]`.
- schema bukan object → `[json]`.

### 6.2 Description built-in

Di `crates/commands/src/builtin.rs`, tambah
`pub const BUILTIN_COMMANDS: &[(&str, &str)]` (nama, deskripsi). `BUILTIN_COMMAND_NAMES`
tetap ada untuk kompatibilitas; tes memastikan kedua daftar berisi nama yang sama.

## 7. Desain eksekusi langsung

### 7.1 Perubahan protokol (`crates/protocol`)

```rust
pub enum Op {
    // ...varian lama...
    RunTool { name: String, arguments: String }, // arguments = JSON object terenkode
    StartMcp,
}

pub enum Event {
    // ...varian lama...
    ToolOutput { turn_id: u64, call_id: String, text: String, truncated: bool },
    McpStartFinished { ok: bool },
}
```

- `arguments` berupa `String`, bukan `serde_json::Value`, agar `Op` tetap `Eq` dan
  bentuk wire stabil. Runner mem-parse JSON dan menghasilkan error `Tool` bila tidak
  valid.
- `ToolOutput` aditif; frontend lama yang belum mengenalnya akan gagal mem-parse
  event. Repo belum punya rilis stabil, jadi ini diterima dan dicatat.

### 7.2 Runtime (`crates/runtime`)

- `TurnRunner` mendapat dua metode default (implementor lama tidak rusak):

  ```rust
  async fn run_tool(&self, ctx: TurnContext, name: String, arguments: String) -> Result<()> {
      Err(NoniusError::Internal("direct tool invocation is not supported".into()))
  }
  async fn start_mcp(&self, ctx: TurnContext) -> Result<bool> { Ok(true) }
  ```

- Antrean `run_loop` berubah dari `VecDeque<UserInput>` menjadi
  `VecDeque<QueuedOp>` dengan `QueuedOp::{Input, Tool, StartMcp}`; urutan tetap.
  `Interrupt` mengosongkan antrean dan membatalkan pekerjaan aktif seperti sekarang.
- `start_tool` mengikuti pola `start_turn`: emit `TurnStarted`, panggil
  `runner.run_tool`, emit `TurnFinished` (`Completed`/`Failed`/`Interrupted`).
- `start_mcp` **bukan** turn: setelah `runner.start_mcp` selesai, emit
  `Event::McpStartFinished { ok }` (`ok: false` bila error atau dibatalkan), tanpa
  `TurnStarted`/`TurnFinished`. Ia tetap mengirim sinyal internal `done` (kanal yang
  sama dengan turn) agar antrean maju. Karena tidak ada event turn, status `busy`
  frontend tidak tersentuh dan tidak ada tabrakan dengan `TurnFinished` turn lain.
- Permission/approval tetap lewat `ApprovalBroker` dan `Op::ApprovalDecision` yang ada.

### 7.3 Agent (`crates/agent`)

`AgentRunner::run_tool`:

0. Bila `self.config.mode != AgentMode::Build`, tolak dengan `NoniusError::Config`
   ("direct tool invocation requires Build mode") agar mode rencana tetap tidak
   mengeksekusi tool. Frontend yang tidak mengekspos mode rencana (TUI/CLI) tidak
   terpengaruh.
1. Parse `arguments` menjadi object JSON; error `NoniusError::Tool` bila gagal.
2. Jika nama bukan tool lokal, diawali prefiks `mcp__`, dan MCP ada, jalankan
   `ensure_started` dengan `RuntimeMcpApproval` (mode sudah dijamin Build oleh
   langkah 0). Prefiks dipakai agar typo tool biasa tidak menyalakan semua server;
   konstanta prefiks diekspos dari `nonius_mcp`.
3. Susun `ToolCall { id: format!("direct-{turn_id}"), name, input }` dan panggil
   `run_tool_call` yang sudah ada, sehingga `before_tool`/`after_tool`, audit log,
   `ToolCallBegin`, dan `ToolCallEnd` berlaku otomatis.
4. `run_tool_call` mendapat parameter `emit_output: bool`; hanya jalur langsung yang
   mengirim `Event::ToolOutput`. Turn model tetap **tidak** mengirim `ToolOutput`,
   sehingga perilaku, notice TUI, dan wire server yang ada tidak berubah.
   `run_tool_with_hooks` diperluas agar mengembalikan `truncated` supaya field itu
   terisi.
5. Urutan event jalur langsung: `ToolCallBegin` → `ToolOutput` → `ToolCallEnd`.
6. Kembalikan `Ok(())`; kegagalan eksekusi tool ditandai `ToolCallEnd { ok: false }`
   dan teks error di `ToolOutput`, bukan `Event::Error` ganda. Kegagalan level runner
   (JSON tidak valid, mode bukan Build) tetap memakai jalur `Event::Error` +
   `TurnFinished { Failed }` seperti `run_turn`.
7. Tool yang tidak dikenal (termasuk MCP yang tidak berjalan) menghasilkan
   `ToolOutput` berisi pesan error dan `ok: false`.

`AgentRunner::start_mcp`: logika `ensure_started` yang sekarang ada di `run_build`
diekstrak ke helper `ensure_mcp(context) -> Result<bool>`. Di mode Build, helper
dijalankan dan kegagalan tiap server tetap dilaporkan sebagai `Event::Error`; nilai
`ok` adalah `report.failed.is_empty()`. Di mode Plan, tidak melakukan apa pun dan
mengembalikan `true` (tidak ada server yang perlu dinyalakan).

### 7.4 Pemetaan argumen teks ke JSON (`Core::resolve_input`)

`InputCommand` di crate `commands` mendapat dua varian:

```rust
pub enum InputCommand {
    // ...varian lama...
    Tool { name: String, arguments: String },
    Skill { name: String, args: String, prompt: String },
}
```

Urutan resolusi input slash: custom command → built-in → tool → skill → unknown.
Custom command diperiksa lebih dulu karena itu perilaku `resolve_input` saat ini;
perubahan hanya menambahkan tool dan skill setelah built-in. (TUI punya lapisan
precedence sendiri, lihat §8.4.)

Aturan argumen tool:

1. Jika `args` diawali `{`, parse sebagai object JSON; selain object → error.
2. Jika schema punya tepat satu `required` bertipe string → `{ "<prop>": args }`;
   `args` kosong → error dengan hint.
3. Jika tidak ada `required` → `{}` hanya bila `args` kosong; selain itu error.
4. Selain itu → error `Usage: /<nama> <json>` beserta hint dari §6.1.

Contoh: `/read Cargo.toml` → `{"path":"Cargo.toml"}`;
`/grep {"pattern":"TODO","path":"src"}` → object apa adanya.

Nama tool MCP yang belum berjalan tidak ada di `self.mcp.definitions()`. Karena itu
nama yang diawali `mcp__` tetap diterima sebagai `InputCommand::Tool` tanpa validasi
registry; `run_tool` yang memulai server (Build) dan melaporkan error bila nama tetap
tidak dikenal. Ini membuat CLI (yang tidak membuka picker dan tidak mengirim
`StartMcp`) tetap bisa memanggil MCP, dan memperkecil jendela race definisi.

Skill lewat `/`: `InputCommand::Skill { name, args, prompt }` dengan
`prompt = body + ("\n\n" + args bila args tidak kosong)`. Body skill **tidak**
diperlakukan sebagai template `$ARGUMENTS`; placeholder bukan kontrak skill. Untuk
`@skill:<nama>`, token diganti body dan teks sesudah token tetap menjadi bagian
prompt, sehingga argumen alami ditulis setelah mention.

### 7.5 Riwayat dan anggaran

- `run_tool` tidak menulis pesan ke store sesi. Alasan: provider menolak
  `ToolResult` tanpa pasangan `ToolUse`; menyimpan pasangan palsu akan merusak
  riwayat. Hasil hanya tampil di transcript frontend.
- Audit log tetap mencatat tool call (lewat `run_tool_call`).
- Tidak ada penggunaan token/budget karena tidak memanggil model.

### 7.6 Start MCP untuk discovery

Tool MCP hanya terlihat di `self.mcp.definitions()` setelah server `Running`.

Keputusan: saat picker `/` **pertama kali** dibuka pada sesi TUI, TUI mengirim
`Op::StartMcp` (sekali per sesi, dijaga flag `mcp_start_requested`). Ini memakai alur
approval yang ada; bila ditolak/gagal, tool MCP tidak muncul dan pengguna mendapat
notice. Karena `start_mcp` tidak memakai `TurnStarted`/`TurnFinished`, status `busy`
dan input picker tidak terganggu. Saat `Event::McpStartFinished` tiba dan picker
masih terbuka, TUI memuat ulang daftar invocable.

Bila pengguna submit task/tool saat `StartMcp` masih berjalan, `Op` itu duduk di
antrean runtime dan baru dijalankan setelah start selesai (urutan FIFO). TUI sudah
menyetel `busy` saat submit, dan satu-satunya `TurnFinished` yang datang berasal dari
turn task/tool itu, jadi `busy` tidak tereset lebih awal.

## 8. Desain TUI

### 8.1 Model item picker

`FilePickerState` diganti hasilnya menjadi `Vec<PickerItem>`:

```rust
pub struct PickerItem {
    pub label: String,  // nama command / path / "skill:nama"
    pub detail: String, // description (boleh kosong untuk file)
    pub hint: String,   // argument hint (boleh kosong)
    pub insert: String, // teks yang disisipkan, mis. "/read " atau "@skill:pdf "
}
```

`PickerAction::Select(String)` tetap; yang dikirim adalah `insert`.

### 8.2 Picker `/`

- Saat `/` dibuka dan setiap query berubah: `AppAction::SearchCommands(query)`
  memanggil `core.invocables()` (murni in-memory: `tools`/`skills`/`commands`/`mcp`
  sudah dibangun saat sesi), menambahkan tabel command TUI, lalu memfilter. Tidak ada
  I/O baru per tombol; tidak perlu cache tambahan.
- Filter: awalan nama, case-insensitive.
- Render per baris: `label` (seleksi), `detail` (redup), `hint` (redup, kanan).
  Maksimal 5 baris terlihat seperti sekarang; teks dipotong sesuai lebar area.

### 8.3 Picker `@`

- Tetap memakai `search_workspace_files` (fuzzy path) untuk file.
- Tambah `Core::search_skills(query, limit)` yang memakai `self.skills` (tanpa scan
  ulang): cocokkan awalan/substring nama skill.
- Jika query diawali `skill:`, buang prefiks itu untuk pencocokan skill (sehingga
  `@skill:p` menemukan `pdf`), dan cocokkan juga terhadap label penuh
  `skill:<nama>`. Pencarian file tetap menerima query mentah; query `skill:...`
  memang tidak akan cocok dengan path sehingga hasil file kosong.
- Gabungkan: file (`label`=path, `insert`=`@path `) lalu skill
  (`label`=`skill:<nama>`, `detail`=description, `insert`=`@skill:<nama> `).
- Judul panel menjadi " Files & skills ".

### 8.4 Submission dan pengecualian TUI

- TUI mengambil token nama invokasi (teks setelah `/` sampai spasi pertama) sebelum
  `core.resolve_input`. Precedence TUI: **custom command** (bila ada di
  `core.command_names()`, serahkan ke `resolve_input`, sama seperti sekarang) →
  **command TUI** (tabel TUI) → sisa resolusi `core`. Jadi `/model` tetap membuka
  picker model meskipun ada tool bernama `model`, tetapi custom command bernama
  `model` tetap menang seperti perilaku lama.
- `InputCommand::Tool` → `AppAction::RunTool { name, arguments }` → submit
  `Op::RunTool`, set `busy` dan push pesan user `/nama args`.
- `InputCommand::Skill` → perlakukan seperti `Custom`: prompt skill + args dikirim
  sebagai task biasa; tampilkan `/nama args`.
- `Event::ToolOutput` → tampilkan sebagai pesan notice berisi teks hasil (dipotong
  bila sangat panjang, dengan penanda truncated).
- `Event::TurnFinished` untuk op tool mengembalikan status dan `busy=false` seperti
  turn biasa.
- `Event::McpStartFinished { ok }` → bila picker `/` sedang terbuka, muat ulang daftar
  invocable; bila `ok` false, tampilkan satu notice. Event ini tidak menyentuh `busy`.

### 8.5 Skill mention `@skill:<nama>`

- Pemilik memilih sintaks ini (keputusan pengguna).
- Pemindaian token mengikuti aturan mention path: `@skill:` harus di awal atau
  didahului karakter non-alphanumerik; nama berakhir di spasi atau `,;!?)]}`.
- `Core::expand_skill_mentions(&self, text) -> Result<String>`: untuk setiap token,
  muat isi skill lewat `SkillIndex::load_content`, ganti token dengan body. Skill
  tidak dikenal atau disabled → `NoniusError::Config` dengan pesan jelas; submit
  dibatalkan.
- Ekspansi dilakukan pada task final (setelah custom command/`Skill` diekspansi),
  sehingga `@skill:` di dalam body command juga bekerja.
- Urutan di frontend: `resolve_input` → `expand_skill_mentions` → `prepare_session_mentions`
  → `Op::UserInput`. Dengan begitu token `@skill:` sudah diganti body sebelum
  resolver lampiran berjalan.
- `nonius_attachments::path_resolver` melewati kandidat yang diawali `skill:` agar
  tidak diperlakukan sebagai path file (jaring pengaman bila ekspansi terlewat).

## 9. Frontend lain

- **CLI REPL**: `resolve_input` bisa menghasilkan `Tool`/`Skill`.
  - `Skill` → prompt, seperti `Custom`.
  - `Tool` → submit `Op::RunTool`, cetak `ToolOutput` lalu `TurnFinished`.
  - `help` menyebut tool/skill tersedia.
- **Exec**: tidak memakai `resolve_input`; tidak berubah.
- **Server WebSocket dan ACP**: tidak diperluas. `ClientOp` server dan prompt ACP
  tetap menerima teks; `RunTool`/`StartMcp` belum dijangkau klien remote. Bila nanti
  dibutuhkan, `ClientOp` perlu varian baru, gating `active`, dan penerusan
  `ToolOutput`/`McpStartFinished`.
- **Gateway**: tidak berubah (tetap prompt teks).

## 10. Testing

Unit/integrasi minimal:

- `protocol`: serde round-trip `Op::RunTool`, `Op::StartMcp`, `Event::ToolOutput`,
  `Event::McpStartFinished`.
- `runtime`: `RunTool` mengeksekusi runner dan mengirim Begin/Output/End; antrean
  campuran input/tool berurutan; `Interrupt` membatalkan eksekusi tool; approval
  ditolak menghasilkan `Deny`; `StartMcp` memanggil runner dan hanya mengirim
  `McpStartFinished` (tanpa `TurnStarted`/`TurnFinished`).
- `agent`: pemanggilan langsung `read` mengemit Begin/Output/End, menjalankan hook
  `before_tool`, menulis audit; tool tidak dikenal → output error `ok=false`;
  MCP fake: `RunTool` memanggil `ensure_started` di Build dan menolak di Plan;
  `start_mcp` Build/Plan.
- `commands`: tabel built-in + deskripsi konsisten; tes parser lama tetap lulus.
- `core`: `invocables` menggabungkan semua sumber, dedupe/precedence, hint dari
  schema; `resolve_input` untuk tool (JSON, satu required string, tanpa required,
  error); ekspansi `@skill:` (valid, tidak dikenal, disabled, beberapa mention);
  `search_skills`.
- `attachments`: `@skill:x` tidak dianggap path.
- `tui`: picker `/` menampilkan detail/hint dan memfilter; picker `@` menggabungkan
  file+skill dan menyisipkan `@skill:name`; query `skill:p` mencocokkan skill `pdf`;
  submit tool mengirim `Op::RunTool`; `ToolOutput` tampil; command TUI tetap menang
  atas tool senama; `McpStartFinished` memuat ulang daftar tanpa mengubah `busy`;
  submit saat MCP start berjalan tetap menjaga `busy` sampai `TurnFinished` tool.
- `cli`: `Tool`/`Skill` dipetakan tanpa error kompilasi; satu tes mapping.

Definition of Done mengikuti prompt.md §11: `cargo fmt --all -- --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
`just platforms`, dan uji PTY manual di Linux (bukan klaim macOS/Windows).

## 11. Dokumentasi yang diperbarui

- `docs/ARCHITECTURE.md`: modul `core::invocables`, alur `Op::RunTool`/`StartMcp`.
- `docs/DESIGN_DECISIONS.md`: alasan perubahan kontrak, precedence nama, `arguments`
  sebagai string, non-persistensi hasil tool, kebijakan `StartMcp` saat picker
  dibuka, sintaks `@skill:`.
- `docs/FEATURES.md`: peta fitur → kode.
- `docs/KEYBINDINGS.md`: perilaku `/` dan `@`.
- `docs/ROADMAP.md` + `docs/STATUS.md`: status tugas dan tes.

## 12. Risiko dan batasan

- **Kompatibilitas wire**: `Event::ToolOutput` dan `Op` baru dapat ditolak klien
  lama. Diterima karena belum ada rilis stabil; dicatat di DESIGN_DECISIONS.
- **UX MCP**: `StartMcp` dipicu saat picker pertama dibuka, sehingga approval MCP
  bisa muncul di luar turn percakapan. Ini disengaja agar tool MCP dapat ditemukan;
  bila pemilik lebih suka approval hanya saat turn pertama, ubah §7.6.
- **Transport lain**: server WebSocket, ACP, dan gateway tidak mendapat `RunTool`;
  pengguna remote tetap memakai prompt teks pada iterasi ini.
- **Tool `task`**: tidak dapat dipanggil lewat `/`; pengguna tetap bisa meminta
  subagent lewat prompt biasa.
- **Argumen bebas teks** hanya dipetakan otomatis untuk tool dengan satu required
  string; tool lain butuh JSON. Hint di selector menjelaskan ini.
- **Bentrok nama**: didokumentasikan dan deterministik; skill selalu bisa lewat
  `@skill:`.
- **Hasil tool tidak masuk riwayat**: resume sesi tidak menampilkan hasil tool
  langsung; audit log tetap ada.
- Skill dari plugin/repo pihak ketiga tetap perlu ditinjau (aturan yang sudah ada).

## 13. Yang diserahkan ke builder

- Susunan persis event (`ToolOutput` sebelum/sesudah `ToolCallEnd` sudah ditetapkan:
  sebelum End; urutan Begin → Output → End).
- Nama helper internal, pembagian modul, dan bentuk tes.
- Detail pemotongan teks di picker dan pemilihan width kolom.
- Tata letak kolom description/hint dan penanganan baris yang lebih lebar dari area.
