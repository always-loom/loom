# Selector Invokasi `/` dan `@` — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Membuat `/` menampilkan dan mengeksekusi command, tool, MCP, dan skill secara langsung, serta membuat `@` memilih file dan skill dalam satu picker.

**Architecture:** Discovery terpadu di `Core` menghasilkan `Invocable` (nama, deskripsi, argument hint). Pemanggilan tool langsung memakai kontrak baru `Op::RunTool` → `TurnRunner::run_tool` di `AgentRunner`, sehingga permission, sandbox, approval, hook, dan audit yang sudah ada tetap berlaku. TUI hanya memetakan `Invocable`/file/skill menjadi item picker dan mengirim `Op`.

**Tech Stack:** Rust 2021, Tokio, Ratatui, Serde, `nonius_protocol`/`runtime`/`agent`/`core`/`commands`/`skills`/`mcp`/`tools`.

**Spec:** `docs/superpowers/specs/2026-12-10-slash-invocables-design.md`

## Global Constraints

- Komentar dan dokumen berbahasa Indonesia; identifier berbahasa Inggris.
- Tidak ada `unwrap()`/`expect()` baru di kode non-tes; error memakai `nonius_protocol::{NoniusError, Result}` di batas crate.
- Tidak ada I/O jaringan atau API key di tes; tes file memakai direktori sementara dan tidak mengasumsikan path Unix.
- `protocol` tidak boleh bergantung pada crate Nonius lain.
- Setiap perubahan kontrak `Op`/`Event` dicatat di `docs/DESIGN_DECISIONS.md`.
- Sebelum selesai: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `just platforms`.
- Commit kecil per tugas dengan pesan `feat:`/`test:`/`docs:`.

## Review Focus

- Approval tool langsung ditolak: file tidak berubah dan hasil ditandai gagal, bukan sukses palsu.
- Argumen tool kosong/JSON rusak: pesan usage jelas dan tool tidak dieksekusi.
- `@skill:` tidak dikenal atau disabled: submit gagal dengan pesan, bukan diabaikan diam-diam.
- `@skill:` di dalam email/path (`a@skill:x`): tidak boleh diekspansi.
- Output tool sangat panjang: frontend menampilkan penanda truncated.

---

### Task 1: Kontrak protokol `RunTool`, `StartMcp`, `ToolOutput`, `McpStartFinished`

**Files:**
- Modify: `crates/protocol/src/op.rs:29-40`
- Modify: `crates/protocol/src/event.rs:40-86`
- Test: `crates/protocol/src/lib.rs:52-75`
- Modify: `frontends/tui/src/app.rs:791-862` (arm sementara agar workspace tetap kompilasi)

**Interfaces:**
- Produces:
  - `Op::RunTool { name: String, arguments: String }`
  - `Op::StartMcp`
  - `Event::ToolOutput { turn_id: u64, call_id: String, text: String, truncated: bool }`
  - `Event::McpStartFinished { ok: bool }`

- [ ] **Step 1: Tulis tes round-trip yang gagal**

Tambahkan ke `op_round_trip_json` dan `event_round_trip_json` di `crates/protocol/src/lib.rs`:

```rust
let op = Op::RunTool {
    name: "read".into(),
    arguments: r#"{"path":"Cargo.toml"}"#.into(),
};
let json = serde_json::to_string(&op).unwrap();
assert!(json.contains("\"type\":\"run_tool\""));
assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);
assert_eq!(serde_json::from_str::<Op>(r#"{"type":"start_mcp"}"#).unwrap(), Op::StartMcp);

let ev = Event::ToolOutput {
    turn_id: 4,
    call_id: "direct-4".into(),
    text: "ok".into(),
    truncated: false,
};
assert_eq!(serde_json::from_str::<Event>(&serde_json::to_string(&ev).unwrap()).unwrap(), ev);
assert_eq!(
    serde_json::from_str::<Event>(r#"{"type":"mcp_start_finished","ok":true}"#).unwrap(),
    Event::McpStartFinished { ok: true }
);
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-protocol`
Expected: FAIL karena varian belum ada.

- [ ] **Step 3: Tambahkan varian**

Di `crates/protocol/src/op.rs` dan `crates/protocol/src/event.rs` tambahkan varian persis seperti Interfaces. Jangan mengubah derive yang ada (`PartialEq, Eq, Serialize, Deserialize`).

- [ ] **Step 4: Tambahkan arm sementara di TUI**

Di `frontends/tui/src/app.rs`, pada `apply_event`, tambahkan:

```rust
Event::ToolOutput { .. } => {}
Event::McpStartFinished { .. } => {}
```

- [ ] **Step 5: Jalankan tes dan clippy crate terkait**

Run: `cargo test -p nonius-protocol`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/protocol/src/op.rs crates/protocol/src/event.rs crates/protocol/src/lib.rs frontends/tui/src/app.rs
git commit -m "feat(protocol): add direct tool invocation ops and events"
```

---

### Task 2: Tabel deskripsi command built-in

**Files:**
- Modify: `crates/commands/src/builtin.rs:27-31`
- Test: `crates/commands/src/builtin.rs` (`mod tests`)

**Interfaces:**
- Produces: `pub const BUILTIN_COMMANDS: &[(&str, &str)]` — pasangan `(nama, deskripsi)`, nama tanpa `/`.
- Mempertahankan: `pub const BUILTIN_COMMAND_NAMES: &[&str]`.

- [ ] **Step 1: Tulis tes yang gagal**

```rust
#[test]
fn builtin_descriptions_cover_every_name() {
    let names: Vec<&str> = BUILTIN_COMMANDS.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, BUILTIN_COMMAND_NAMES);
    assert!(BUILTIN_COMMANDS.iter().all(|(_, description)| !description.trim().is_empty()));
}
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-commands builtin_descriptions_cover_every_name`
Expected: FAIL karena `BUILTIN_COMMANDS` belum ada.

- [ ] **Step 3: Tambahkan tabel**

```rust
/// Nama dan deskripsi setiap command built-in, tanpa garis miring.
pub const BUILTIN_COMMANDS: &[(&str, &str)] = &[
    ("clear", "Clear the current transcript"),
    ("exit", "Exit the session"),
    ("help", "Show available commands and usage"),
    ("quit", "Exit the session"),
    ("rewind", "Restore a checkpoint, optionally by id"),
    ("undo", "Undo the last file change"),
];
```

`BUILTIN_COMMAND_NAMES` tetap seperti sekarang.

- [ ] **Step 4: Jalankan tes**

Run: `cargo test -p nonius-commands`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/commands/src/builtin.rs
git commit -m "feat(commands): describe built-in commands"
```

---

### Task 3: Runtime menjalankan `RunTool` dan `StartMcp`

**Files:**
- Modify: `crates/runtime/src/session.rs:17-156`
- Test: `crates/runtime/src/session.rs` (`mod tests`)

**Interfaces:**
- Produces:
  - `TurnRunner::run_tool(&self, ctx: TurnContext, name: String, arguments: String) -> Result<()>` (default: `Err(NoniusError::Internal("direct tool invocation is not supported"))`).
  - `TurnRunner::start_mcp(&self, ctx: TurnContext) -> Result<bool>` (default: `Ok(true)`).
- Perilaku:
  - `Op::RunTool` → `TurnStarted`, `runner.run_tool`, `TurnFinished` (`Completed`/`Failed`/`Interrupted`).
  - `Op::StartMcp` → hanya `Event::McpStartFinished { ok }`; `ok = result.unwrap_or(false)`; error non-cancel memancarkan `Event::Error` lebih dulu.

- [ ] **Step 1: Tulis tes yang gagal**

Tambahkan mode `RunTool` dan `StartMcp` ke `MockRunner`:

```rust
Mode::RunTool => {
    ctx.events.emit(Event::ToolOutput {
        turn_id: ctx.turn_id,
        call_id: "direct".into(),
        text: format!("ran {name}"),
        truncated: false,
    });
    Ok(())
}
Mode::StartMcp => Ok(true),
```

Tes:

```rust
#[tokio::test]
async fn direct_tool_op_runs_runner_and_finishes_turn() {
    let h = spawn_session(Arc::new(MockRunner(Mode::RunTool)));
    let mut rx = h.subscribe();
    h.submit(Op::RunTool { name: "read".into(), arguments: "{}".into() }).await.unwrap();
    wait_for(&mut rx, |e| matches!(e, Event::TurnStarted { .. })).await;
    wait_for(&mut rx, |e| matches!(e, Event::ToolOutput { .. })).await;
    wait_for(&mut rx, finished(1, FinishReason::Completed)).await;
}

#[tokio::test]
async fn start_mcp_emits_only_mcp_finished() {
    let h = spawn_session(Arc::new(MockRunner(Mode::StartMcp)));
    let mut rx = h.subscribe();
    h.submit(Op::StartMcp).await.unwrap();
    let ev = wait_for(&mut rx, |e| matches!(e, Event::McpStartFinished { .. })).await;
    assert_eq!(ev, Event::McpStartFinished { ok: true });
    assert!(rx.try_recv().is_err(), "no turn events expected");
}
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-runtime`
Expected: FAIL karena varian `Op` belum ditangani / trait belum punya metode.

- [ ] **Step 3: Implementasikan antrean**

Ubah `queue: VecDeque<UserInput>` menjadi:

```rust
enum QueuedOp {
    Input(UserInput),
    Tool { name: String, arguments: String },
    StartMcp,
}
let mut queue: VecDeque<QueuedOp> = VecDeque::new();
```

Pada `Some(Op::UserInput(input))`, `Op::RunTool { .. }`, dan `Op::StartMcp`: bila `current.is_none()` jalankan `start_turn`/`start_tool`/`start_mcp`, selain itu `queue.push_back(...)`. Pada `done_rx`, ambil `queue.pop_front()` dan jalankan sesuai varian.

Tambahkan `start_tool` (salinan pola `start_turn`, memanggil `runner.run_tool`) dan `start_mcp`:

```rust
fn start_mcp<R: TurnRunner>(...) -> Running {
    let task = tokio::spawn(async move {
        let ok = match runner.start_mcp(ctx).await {
            Ok(ok) => ok && !token.is_cancelled(),
            Err(NoniusError::Cancelled) => false,
            Err(error) => {
                events.emit(Event::Error { message: error.to_string() });
                false
            }
        };
        events.emit(Event::McpStartFinished { ok });
        let _ = done.send(());
    });
    Running { cancel, task }
}
```

- [ ] **Step 4: Jalankan tes**

Run: `cargo test -p nonius-runtime`
Expected: PASS (termasuk tes antrean lama).

- [ ] **Step 5: Commit**

```bash
git add crates/runtime/src/session.rs
git commit -m "feat(runtime): run direct tool ops and MCP startup"
```

---

### Task 4: Katalog `Invocable` di `Core`

**Files:**
- Create: `crates/core/src/invocables.rs`
- Modify: `crates/core/src/lib.rs` (deklarasi modul + re-export + method `invocables`/`search_skills`)
- Test: `crates/core/tests/invocables.rs` (baru)

**Interfaces:**
- Produces:
  - `pub struct Invocable { pub name: String, pub description: String, pub argument_hint: Option<String>, pub kind: InvocableKind }`
  - `pub enum InvocableKind { Builtin, Custom, Skill, Tool, Mcp }`
  - `Core::invocables(&self) -> Vec<Invocable>` (dedupe nama dengan urutan Custom → Builtin → Tool → Mcp → Skill).
  - `Core::search_skills(&self, query: &str, limit: usize) -> Vec<Invocable>` (hanya `kind == Skill`; query `skill:x` diperlakukan sebagai `x`; cocokkan awalan/substring case-insensitive; urut nama).

- [ ] **Step 1: Tulis tes integrasi yang gagal**

`crates/core/tests/invocables.rs` (pola `config()`/`CoreBuilder::from_config` dari `crates/core/tests/core_agent.rs`):

```rust
#[tokio::test]
async fn invocables_merge_commands_skills_tools_and_builtins() {
    let root = TempDir::new();
    write(&root, ".nonius/commands/review.md", "---\ndescription: Review the diff\nargument-hint: <files...>\n---\nReview $ARGUMENTS\n");
    write(&root, ".nonius/skills/pdf/SKILL.md", "---\nname: pdf\ndescription: Read and edit PDF files\n---\nUse the PDF workflow.\n");
    let core = CoreBuilder::from_config(config(), root.path())
        .with_provider(Arc::new(MockProvider::new()))
        .with_session_store(SessionStore::in_memory().unwrap())
        .build()
        .unwrap();
    let items = core.invocables();
    let get = |name: &str| items.iter().find(|item| item.name == name).unwrap();
    assert!(!get("help").description.is_empty());
    assert_eq!(get("review").argument_hint.as_deref(), Some("<files...>"));
    assert_eq!(get("read").argument_hint.as_deref(), Some("<path>"));
    assert_eq!(get("pdf").kind, nonius_core::InvocableKind::Skill);
}

#[tokio::test]
async fn custom_command_wins_over_same_named_tool() {
    // tulis .nonius/commands/read.md, lalu:
    let read = core.invocables().into_iter().find(|item| item.name == "read").unwrap();
    assert_eq!(read.kind, nonius_core::InvocableKind::Custom);
    assert_eq!(read.description, "Custom read");
}

#[tokio::test]
async fn search_skills_accepts_skill_prefix_and_name_substring() {
    // skill pdf dan spreadsheet
    assert_eq!(core.search_skills("skill:p", 10)[0].name, "pdf");
    assert_eq!(core.search_skills("sheet", 10)[0].name, "spreadsheet");
}
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-core --test invocables`
Expected: FAIL karena `Core::invocables` belum ada.

- [ ] **Step 3: Implementasikan katalog**

Di `crates/core/src/invocables.rs`:

```rust
pub fn argument_hint(schema: &serde_json::Value) -> String {
    let required = schema.get("required").and_then(serde_json::Value::as_array);
    let names: Vec<&str> = required
        .map(|values| values.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    if names.is_empty() {
        return "[json]".into();
    }
    names.iter().map(|name| format!("<{name}>")).collect::<Vec<_>>().join(" ")
}
```

Tambahkan `pub(crate) fn dedupe(items: Vec<Invocable>) -> Vec<Invocable>` yang mempertahankan kemunculan pertama per nama.

Di `crates/core/src/lib.rs`:

```rust
pub fn invocables(&self) -> Vec<Invocable> {
    let mut items = Vec::new();
    // Custom (CommandIndex), Builtin (BUILTIN_COMMANDS), ToolRegistry::definitions,
    // McpProvider::definitions, SkillIndex::available.
    invocables::dedupe(items)
}

pub fn search_skills(&self, query: &str, limit: usize) -> Vec<Invocable> { /* lihat spesifikasi */ }
```

Re-export `pub use invocables::{Invocable, InvocableKind};`. Jangan menambah I/O atau menyalakan MCP di sini.

- [ ] **Step 4: Jalankan tes**

Run: `cargo test -p nonius-core --test invocables`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/core/src/invocables.rs crates/core/src/lib.rs crates/core/tests/invocables.rs
git commit -m "feat(core): add unified invocable catalog"
```

---

### Task 5: Agent mengeksekusi tool langsung dan menyalakan MCP

**Files:**
- Modify: `crates/mcp/src/tool.rs:6-9`, `crates/mcp/src/lib.rs:10-13` (ekspos prefiks)
- Modify: `crates/agent/src/loop.rs:286-305`, `415-504`, `968-975`
- Test: `crates/agent/tests/turn_loop.rs`

**Interfaces:**
- Produces `nonius_mcp::TOOL_PREFIX: &str = "mcp__"`.
- Produces `AgentRunner` implementations untuk `run_tool`/`start_mcp`.
- Mengubah internal: `run_tool_call(..., emit_output: bool)`; `run_tool_with_hooks` mengembalikan `(String, ToolOutcome, bool /*truncated*/)`.

- [ ] **Step 1: Tulis tes yang gagal**

Tambahkan helper `collect_until_finished` dan tiga tes:

```rust
#[tokio::test]
async fn direct_tool_call_emits_output_between_begin_and_end() {
    let temp = TestDir::new();
    let mut tools = ToolRegistry::new();
    tools.register(NamedTool("echo")).unwrap();
    let runner = Arc::new(runner(Arc::new(MockProvider::new()), shared_store(temp.path()),
        temp.path(), AgentMode::Build, Arc::new(TestGuard::default()), tools));
    let session = spawn_session(runner);
    let mut events = session.subscribe();
    session.submit(Op::RunTool { name: "echo".into(), arguments: "{}".into() }).await.unwrap();
    let events = collect_until_finished(&mut events, FinishReason::Completed).await;
    let kinds: Vec<&str> = events.iter().filter_map(|e| match e {
        Event::ToolCallBegin { .. } => Some("begin"),
        Event::ToolOutput { .. } => Some("output"),
        Event::ToolCallEnd { .. } => Some("end"),
        _ => None,
    }).collect();
    assert_eq!(kinds, ["begin", "output", "end"]);
}

#[tokio::test]
async fn direct_tool_call_unknown_tool_is_a_failed_output() {
    // submit "missing"; assert ToolOutput mengandung "not registered", ToolCallEnd ok=false,
    // TurnFinished Completed.
}

#[tokio::test]
async fn direct_tool_call_is_rejected_in_plan_mode() {
    // AgentMode::Plan; assert Event::Error + TurnFinished Failed dan tidak ada ToolCallBegin.
}

#[tokio::test]
async fn direct_mcp_tool_starts_server_then_executes() {
    // FakeMcp::new(vec![definition("mcp__mock__echo")]);
    // submit RunTool ke nama itu; assert starts()==1, ToolOutput=="fake:{}", End ok=true.
}
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-agent --test turn_loop direct_`
Expected: FAIL.

- [ ] **Step 3: Ekspos prefiks MCP**

Di `crates/mcp/src/tool.rs`:

```rust
/// Prefiks nama tool MCP yang dipetakan ke registry.
pub const TOOL_PREFIX: &str = "mcp__";
const PREFIX: &str = TOOL_PREFIX;
```

Re-export di `crates/mcp/src/lib.rs`: `pub use tool::TOOL_PREFIX;`.

- [ ] **Step 4: Ekstrak `ensure_mcp` dan tambahkan metode runner**

Di `crates/agent/src/loop.rs`, pindahkan blok `run_build` baris 288-305 menjadi:

```rust
async fn ensure_mcp(&self, context: &TurnContext) -> Result<bool> {
    let Some(mcp) = &self.mcp else { return Ok(true); };
    let approval = RuntimeMcpApproval { /* seperti sekarang */ };
    let report = tokio::select! {
        biased;
        _ = context.cancel.cancelled() => return Err(NoniusError::Cancelled),
        report = mcp.ensure_started(&approval, &context.cancel) => report?,
    };
    for (name, message) in &report.failed {
        context.events.emit(Event::Error {
            message: format!("MCP server '{name}' failed to start: {message}"),
        });
    }
    Ok(report.failed.is_empty())
}
```

`run_build` memanggil `self.ensure_mcp(context).await?;`.

Tambahkan ke `impl TurnRunner for AgentRunner`:

```rust
async fn run_tool(&self, context: TurnContext, name: String, arguments: String) -> Result<()> {
    if self.config.mode != AgentMode::Build {
        return Err(NoniusError::Config(
            "direct tool invocation requires Build mode".into(),
        ));
    }
    let input: serde_json::Value = serde_json::from_str(&arguments).map_err(|error| {
        NoniusError::Tool { name: name.clone(), message: format!("arguments must be a JSON object: {error}") }
    })?;
    if !input.is_object() {
        return Err(NoniusError::Tool { name: name.clone(), message: "arguments must be a JSON object".into() });
    }
    if self.tools.get(&name).is_none() && name.starts_with(nonius_mcp::TOOL_PREFIX) && self.mcp.is_some() {
        self.ensure_mcp(&context).await?;
    }
    let call = ToolCall { id: format!("direct-{}", context.turn_id), name, input };
    let definitions = self.tool_definitions();
    self.run_tool_call(&context, &call, &definitions, true).await?;
    Ok(())
}

async fn start_mcp(&self, context: TurnContext) -> Result<bool> {
    if self.config.mode == AgentMode::Build {
        self.ensure_mcp(&context).await
    } else {
        Ok(true)
    }
}
```

- [ ] **Step 5: Plumb `truncated` dan `emit_output`**

Ubah `run_tool_with_hooks` agar cabang sukses mengembalikan `(output.text, ToolOutcome::Succeeded, output.truncated)`; cabang lain menambahkan `false`. Di `run_tool_call`, tambahkan parameter `emit_output`, bangun konten transkrip dengan penanda `\n[output truncated]`, dan sebelum `ToolCallEnd`:

```rust
if emit_output {
    let (text, truncated) = match &result {
        Ok((raw, _, truncated)) => (raw.clone(), *truncated),
        Err(error) => (error.to_string(), false),
    };
    context.events.emit(Event::ToolOutput {
        turn_id: context.turn_id,
        call_id: call.id.clone(),
        text,
        truncated,
    });
}
```

Semua pemanggil `run_tool_call` di `run_build` memakai `false`.

- [ ] **Step 6: Jalankan tes**

Run: `cargo test -p nonius-agent`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/mcp/src/tool.rs crates/mcp/src/lib.rs crates/agent/src/loop.rs crates/agent/tests/turn_loop.rs
git commit -m "feat(agent): execute direct tool calls and start MCP on demand"
```

---

### Task 6: Resolusi input dan skill mention end-to-end

**Files:**
- Modify: `crates/commands/src/builtin.rs:13-25` (`InputCommand` varian baru)
- Create: `crates/core/src/input.rs` (`tool_arguments`, `expand_skill_mentions`)
- Modify: `crates/core/src/lib.rs` (`resolve_input`, `expand_skill_mentions`)
- Modify: `crates/attachments/src/path_resolver.rs:52-97`
- Modify: `frontends/exec/src/output.rs:47-176` (`run_tool`, refactor `run_op`)
- Modify: `frontends/cli/src/main.rs:356-439`
- Modify: `frontends/tui/src/app.rs` (`AppAction::RunTool`, arm `ToolOutput`)
- Modify: `frontends/tui/src/lib.rs:185-226`, `373-393`
- Test: `crates/core/tests/invocations.rs` (baru), `crates/attachments/src/path_resolver.rs`, `frontends/tui/src/app.rs`

**Interfaces:**
- `InputCommand::Tool { name: String, arguments: String }`
- `InputCommand::Skill { name: String, args: String, prompt: String }`
- `Core::expand_skill_mentions(&self, text: &str) -> Result<String>`
- `pub async fn run_tool(session, events, name: &str, arguments: &str, format) -> Result<TurnOutcome>` di `nonius_exec::output`.

- [ ] **Step 1: Tulis tes core yang gagal**

`crates/core/tests/invocations.rs`:

```rust
#[tokio::test]
async fn resolves_tool_from_one_required_string() {
    let command = core().resolve_input("/read Cargo.toml").unwrap();
    assert_eq!(command, nonius_core::InputCommand::Tool {
        name: "read".into(),
        arguments: r#"{"path":"Cargo.toml"}"#.into(),
    });
}

#[tokio::test]
async fn resolves_tool_from_json_object() {
    let command = core().resolve_input(r#"/grep {"pattern":"TODO","path":"src"}"#).unwrap();
    assert_eq!(command, nonius_core::InputCommand::Tool {
        name: "grep".into(),
        arguments: r#"{"pattern":"TODO","path":"src"}"#.into(),
    });
}

#[tokio::test]
async fn tool_without_arguments_requires_json_usage() {
    let error = core().resolve_input("/read").unwrap_err().to_string();
    assert!(error.contains("Usage: /read <path>"), "{error}");
}

#[tokio::test]
async fn unknown_mcp_tool_is_accepted_before_server_starts() {
    let command = core().resolve_input(r#"/mcp__github__create_issue {"title":"x"}"#).unwrap();
    assert!(matches!(command, nonius_core::InputCommand::Tool { .. }));
}

#[tokio::test]
async fn resolves_skill_and_expands_mentions() {
    let core = core_with_skill("pdf", "Read PDF files", "Use the PDF workflow.");
    assert!(matches!(core.resolve_input("/pdf show page 2").unwrap(), nonius_core::InputCommand::Skill { .. }));
    let expanded = core.expand_skill_mentions("read @skill:pdf then summarize").unwrap();
    assert_eq!(expanded, "read Use the PDF workflow. then summarize");
    assert!(core.expand_skill_mentions("mail a@skill:pdf").unwrap().contains("a@skill:pdf"));
    assert!(core.expand_skill_mentions("@skill:missing").is_err());
}
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-core --test invocations`
Expected: FAIL.

- [ ] **Step 3: Implementasikan resolver dan ekspansi**

Di `crates/commands/src/builtin.rs` tambahkan dua varian `InputCommand`.

Di `crates/core/src/input.rs`:

```rust
pub(crate) fn tool_arguments(schema: Option<&serde_json::Value>, args: &str) -> Result<String>
pub(crate) fn expand_skill_mentions(
    text: &str,
    load: impl FnMut(&str) -> Result<String>,
) -> Result<String>
```

Aturan `tool_arguments`: JSON object bila diawali `{`; satu `required` bertipe `string` memakai teks apa adanya; tanpa `required` menerima `{}` hanya bila args kosong; selain itu `NoniusError::Config("Usage: /<name> <hint>")`. Untuk schema `None` (MCP belum berjalan) perlakukan seperti tanpa `required`.

Aturan ekspansi: token `@skill:<nama>` harus di awal atau didahului karakter non-alphanumerik; nama berakhir di spasi atau `,;!?)]}`; muat body lewat closure; satu lintasan, tanpa ekspansi rekursif.

Di `Core::resolve_input`, setelah custom command dan setelah built-in non-`Unknown`, coba tool (registry atau prefiks `mcp__`), lalu skill yang tersedia. `Core::expand_skill_mentions` memanggil helper dengan `|name| self.skills.load_content(name).map_err(|error| NoniusError::Config(format!("could not load skill '{name}': {error}")))`.

Di `crates/attachments/src/path_resolver.rs`, lewati kandidat yang diawali `skill:` di `mention_paths`, dan tambahkan tes `@skill:pdf` tidak menghasilkan path.

- [ ] **Step 4: Tulis tes TUI yang gagal**

Di `frontends/tui/src/app.rs`:

```rust
#[test]
fn tool_output_is_shown_as_notice() {
    let mut app = App::new();
    app.apply_event(Event::ToolOutput {
        turn_id: 1,
        call_id: "direct-1".into(),
        text: "hello".into(),
        truncated: true,
    });
    assert!(app.transcript_contains("hello"));
    assert!(app.transcript_contains("[output truncated]"));
}
```

Tambahkan helper `#[cfg(test)] fn transcript_contains(&self, needle: &str) -> bool`.

- [ ] **Step 5: Sambungkan frontend**

- `frontends/exec/src/output.rs`: ekstrak isi `run_turn` menjadi `async fn run_op(session, events, op, format)`; `run_turn` memanggilnya dengan `Op::UserInput`, tambah `pub async fn run_tool(...)` dengan `Op::RunTool`. Tangani `Event::ToolOutput { text, truncated, .. }` dengan menambahkan ke `text` hasil dan mencetak teks di mode `Text` (tambahkan `[output truncated]` bila flag).
- CLI: `InputCommand::Skill { prompt, .. }` diperlakukan seperti `Custom`; `InputCommand::Tool { name, arguments }` memanggil `output::run_tool`. Sebelum submit task/custom/skill, panggil `core.expand_skill_mentions`.
- TUI: tambah `AppAction::RunTool { name, arguments }`; di `dispatch_action`, `app.begin_turn(format!("/{name} {arguments}"))` lalu submit `Op::RunTool`; pada error panggil `submission_failed`. Untuk `InputCommand::Task`, `Custom`, dan `Skill`, panggil `core.expand_skill_mentions` sebelum `prepare_session_mentions`. `InputCommand::Skill` memakai jalur `Custom` (display `/name args`).

- [ ] **Step 6: Jalankan tes**

Run: `cargo test -p nonius-core --test invocations && cargo test -p nonius-attachments && cargo test -p nonius-tui && cargo test -p nonius-agent`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/commands/src/builtin.rs crates/core/src/input.rs crates/core/src/lib.rs \
  crates/attachments/src/path_resolver.rs frontends/exec/src/output.rs \
  frontends/cli/src/main.rs frontends/tui/src/app.rs frontends/tui/src/lib.rs \
  crates/core/tests/invocations.rs
git commit -m "feat: resolve and dispatch direct tool and skill invocations"
```

---

### Task 7: Picker `/` dan `@` dengan deskripsi, hint, dan skill

**Files:**
- Modify: `frontends/tui/src/file_picker.rs` (tipe item)
- Modify: `frontends/tui/src/app.rs` (tabel command TUI, item builder, render, StartMcp)
- Modify: `frontends/tui/src/lib.rs` (pencarian file+skill, StartMcp, refresh)
- Test: `frontends/tui/src/file_picker.rs`, `frontends/tui/src/app.rs`

**Interfaces:**
- `pub struct PickerItem { pub label: String, pub detail: String, pub hint: String, pub insert: String }`
- `FilePickerState::results(&self) -> &[PickerItem]`, `set_results(Vec<PickerItem>)`
- `pub fn command_items(invocables: Vec<nonius_core::Invocable>, query: &str) -> Vec<PickerItem>`
- `pub fn file_items(files: Vec<String>, skills: Vec<nonius_core::Invocable>) -> Vec<PickerItem>`

- [ ] **Step 1: Tulis tes yang gagal**

Di `file_picker.rs`:

```rust
#[test]
fn select_returns_insert_text() {
    let mut picker = FilePickerState::default();
    picker.set_results(vec![PickerItem {
        label: "read".into(),
        detail: "Read a file".into(),
        hint: "<path>".into(),
        insert: "/read ".into(),
    }]);
    assert_eq!(picker.handle_key(KeyAction::Submit), PickerAction::Select("/read ".into()));
}
```

Di `app.rs`:

```rust
#[test]
fn command_items_filter_and_keep_detail_and_hint() {
    let items = command_items(vec![invocable("read", "Read a file", Some("<path>"), InvocableKind::Tool)], "re");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].detail, "Read a file");
    assert_eq!(items[0].hint, "<path>");
    assert_eq!(items[0].insert, "/read ");
}

#[test]
fn file_items_append_skills_with_skill_insert() {
    let items = file_items(vec!["src/main.rs".into()], vec![invocable("pdf", "PDFs", None, InvocableKind::Skill)]);
    assert_eq!(items[0].insert, "@src/main.rs ");
    assert_eq!(items[1].label, "skill:pdf");
    assert_eq!(items[1].insert, "@skill:pdf ");
}
```

- [ ] **Step 2: Jalankan tes, pastikan gagal**

Run: `cargo test -p nonius-tui`
Expected: FAIL.

- [ ] **Step 3: Implementasikan tipe item dan builder**

Ganti `results: Vec<String>` menjadi `Vec<PickerItem>`; perbarui `handle_key`, `set_results`, semua pemanggil, dan render.

Di `app.rs`, ganti `TUI_COMMAND_NAMES` (pindahkan dari `lib.rs`) dengan:

```rust
const TUI_COMMANDS: &[(&str, &str)] = &[
    ("copy", "Copy the last assistant response"),
    ("doctor", "Show workspace and configuration diagnostics"),
    ("model", "Choose the active model"),
    ("models", "List available models"),
    ("paste-image", "Paste an image from the clipboard"),
    ("resume", "Resume a saved session"),
    ("save-copy", "Copy the session transcript"),
    ("sessions", "List saved sessions"),
];
```

`command_items`: panggil `core.invocables()` di pemanggil (bukan di builder), gabungkan command TUI dengan aturan: entri TUI menggantikan entri core non-`Custom` bernama sama; `Custom` menang. Urutkan berdasarkan `label`, filter awalan case-insensitive.

`file_items`: file dulu (`insert = format!("@{path} ")`), lalu skill (`label = skill:<name>`, `insert = @skill:<name> `).

Tambahkan `App::mcp_start_requested()`, `mark_mcp_start_requested()`, `command_picker_open()`, `command_picker_query()`.

- [ ] **Step 4: Sambungkan pencarian dan StartMcp**

Di `lib.rs`:

```rust
AppAction::SearchCommands(query) => {
    if !app.mcp_start_requested() {
        session.handle().submit(Op::StartMcp).await?;
        app.mark_mcp_start_requested();
    }
    app.set_command_results(app::command_items(core.invocables(), &query));
}
AppAction::SearchFiles(query) => {
    let files = core.search_workspace_files(&query, 100).await?;
    let skills = core.search_skills(&query, 50);
    app.set_file_results(app::file_items(files, skills));
}
```

Pada event loop, setelah `app.apply_event(event)`, bila event adalah `Event::McpStartFinished` dan `app.command_picker_open()`, hitung ulang `command_items(core.invocables(), app.command_picker_query())` lalu `set_command_results`.

- [ ] **Step 5: Render**

`render_command_picker` dan `render_file_picker` menampilkan `label`, lalu `detail` (gaya redup), lalu `hint` (gaya redup). Judul panel `@` menjadi `" Files & skills "`. Biarkan `Paragraph` memotong teks yang melebihi lebar.

- [ ] **Step 6: Jalankan tes**

Run: `cargo test -p nonius-tui`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add frontends/tui/src/file_picker.rs frontends/tui/src/app.rs frontends/tui/src/lib.rs
git commit -m "feat(tui): show descriptions, hints, and skills in selectors"
```

---

### Task 8: Dokumentasi dan verifikasi penuh

**Files:**
- Modify: `docs/ARCHITECTURE.md`
- Modify: `docs/DESIGN_DECISIONS.md`
- Modify: `docs/FEATURES.md`
- Modify: `docs/KEYBINDINGS.md`
- Modify: `docs/ROADMAP.md`, `docs/STATUS.md`

- [ ] **Step 1: Catat keputusan dan alur**

- `ARCHITECTURE.md`: modul `core::invocables`, alur `Op::RunTool`/`Op::StartMcp`, dan pemisahan discovery (core) dari presentasi (TUI).
- `DESIGN_DECISIONS.md`: alasan `arguments` berupa string JSON, precedence Custom → Builtin → Tool → Mcp → Skill, hasil tool tidak masuk riwayat, `StartMcp` saat picker pertama, sintaks `@skill:`.
- `FEATURES.md`, `KEYBINDINGS.md`: perilaku `/` dan `@`, daftar sumber item.
- `ROADMAP.md`, `STATUS.md`: tandai fitur selesai beserta tes yang menutupinya.

- [ ] **Step 2: Jalankan verifikasi penuh**

Run: `just check`
Expected: fmt, clippy `-D warnings`, dan seluruh tes PASS.

Run: `just platforms`
Expected: PASS untuk ketiga target yang didukung (atau catat target yang tidak tersedia).

- [ ] **Step 3: Uji PTY manual di Linux**

Bangun dan pasang binary:

```bash
cargo build --release -p nonius-cli
install -m 755 target/release/nonius ~/.local/bin/nonius
```

Jalankan `nonius`, lalu verifikasi:
- `/` menampilkan nama + deskripsi + hint, tanpa heading kategori.
- `/read Cargo.toml` meminta approval (bila kebijakan meminta) lalu menampilkan isi file sebagai output tool.
- `@` menampilkan file dan `skill:<nama>`; memilih skill menyisipkan `@skill:<nama> `.
- `@skill:<nama>` mengirim prompt yang berisi body skill.
- Setelah `McpStartFinished`, tool MCP muncul di `/`.

- [ ] **Step 4: Commit**

```bash
git add docs
git commit -m "docs: document direct slash invocation and selectors"
```

---

## Execution Notes

- Jangan menyalakan MCP dari `Core`; hanya `Op::StartMcp`/`run_tool` yang boleh.
- Jangan menambah kategori atau pengelompokan pada picker.
- Bila ada nama tool yang bentrok dengan command TUI, pertahankan precedence yang sudah ditetapkan; jangan mengubah tes menjadi lebih longgar.
