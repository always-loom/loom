# Format ekstensi (DRAF — cocokkan dengan spesifikasi resmi terbaru sebelum implementasi)

Tujuan: skill/plugin dari ekosistem lain (mis. marketplace bergaya Claude) bisa dipasang bila formatnya sama.
Verifikasi dokumentasi resmi sebelum menulis parser; format dapat berubah.

## Skill
Folder berisi `SKILL.md`:
```
---
name: nama-skill
description: Kapan skill ini dipakai (dibaca agent untuk memutuskan memuatnya)
---
Isi instruksi...
```
Lokasi: `~/.loom/skills/`, `./.loom/skills/`. Hanya `name`+`description` masuk konteks awal; isi dimuat saat relevan.

## Plugin
Bundel: `plugin.json` + `skills/` + `.mcp.json` + `commands/` + definisi hook. Contoh: `examples/plugin/`.

## Marketplace
Repo dengan `marketplace.json` yang memetakan nama plugin → sumber (git/path). Install:
`loom plugin marketplace add owner/repo` → `loom plugin install nama@marketplace`.

## MCP
`loom mcp add nama -- npx -y paket` (stdio) atau URL (HTTP). Server MCP dijalankan sebagai subprocess di bawah sandbox
dan butuh approval pertama kali.

## Custom tool
Di `loom.toml`: `[[tools]] name/description/command/input_schema`. Lihat `examples/loom.toml`.
