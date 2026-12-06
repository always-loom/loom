# Format ekstensi (DRAF untuk plugin/marketplace; bagian Skill dan Custom tool sudah diimplementasikan)

Tujuan: skill/plugin dari ekosistem lain (mis. marketplace bergaya Claude) bisa dipasang bila formatnya sama.
Verifikasi dokumentasi resmi sebelum menulis parser; format dapat berubah.

## Skill

Folder berisi `SKILL.md` dengan frontmatter subset YAML (`name`, `description`, opsional
`disable-model-invocation: true`):

```
---
name: nama-skill
description: Kapan skill ini dipakai.
---

Isi instruksi...
```

Lokasi: `~/.loom/skills/<nama>/SKILL.md` dan `./.loom/skills/<nama>/SKILL.md`; skill proyek
menimpa global dengan nama sama. Hanya `name`+`description` (dan status nonaktif) masuk indeks
prompt; isi dimuat saat relevan lewat tool `skill` atau `loom skills load <nama>`. Skill rusak
dilewati dengan warning dan tidak menggagalkan sesi. Format ini sederhana: scalar `key: value`,
tanpa nested mapping/multi-line YAML.

## Plugin
Bundel: `plugin.json` + `skills/` + `.mcp.json` + `commands/` + definisi hook. Contoh: `examples/plugin/`.

## Marketplace
Repo dengan `marketplace.json` yang memetakan nama plugin → sumber (git/path). Install:
`loom plugin marketplace add owner/repo` → `loom plugin install nama@marketplace`.

## MCP
`loom mcp add nama -- npx -y paket` (stdio) atau URL (HTTP). Server MCP dijalankan sebagai subprocess di bawah sandbox
dan butuh approval pertama kali.

## Custom tool

Di `loom.toml`: `[[tools]] name/description/command/input_schema`. Command dijalankan langsung
sebagai program + argumen (bukan shell), placeholder harus berada di `input_schema` dan `required`,
dan tool mewarisi permission/sandbox/timeout seperti tool `shell`. Contoh lengkap: `examples/loom.toml`
dan bagian “Custom tools dari konfigurasi” di `docs/CONFIGURATION.md`. Periksa definisi dengan
`loom tools list` tanpa memulai model.
