# Format ekstensi (diimplementasikan)

Bagian ini mencakup plugin, marketplace, dan installer yang diimplementasikan pada
roadmap 3.5. Format sengaja sederhana dan dapat diperiksa tanpa menjalankan model.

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

Lokasi: `~/.nonius/skills/<nama>/SKILL.md`, `./.nonius/skills/<nama>/SKILL.md`, dan plugin
`skills/<nama>/SKILL.md`; skill proyek menimpa global dengan nama sama. Hanya `name`+
`description` (dan status nonaktif) masuk indeks prompt; isi dimuat saat relevan lewat tool
`skill` atau `nonius skills load <nama>`. Skill rusak dilewati dengan warning dan tidak
menggagalkan sesi. Format ini sederhana: scalar `key: value`, tanpa nested mapping/multi-line YAML.

## Plugin

Bundel plugin berisi `plugin.json` (atau `.nonius-plugin/plugin.json`) serta aset relatifnya:

```
plugin.json
skills/<nama>/SKILL.md
commands/<nama>.md
.mcp.json
```

Contoh: `examples/plugin/`. Manifest:

```json
{
  "name": "example-plugin",
  "version": "0.1.0",
  "description": "Plugin contoh",
  "skills": "skills/",
  "commands": "commands/",
  "mcp": ".mcp.json",
  "hooks": [
    { "event": "before_tool", "command": "./hooks/guard.sh", "match": "write|edit", "timeout_ms": 5000 }
  ]
}
```

Field `skills`, `commands`, dan `mcp` opsional; bila dihilangkan, loader memeriksa
`skills/`, `commands/`, dan `.mcp.json` sebagai default. Path harus relatif dan tidak boleh
memakai `..` (penyerangan path ditolak). `name` tidak boleh mengandung `/` atau `\`, dan
`event` hook harus salah satu `session_start`, `before_tool`, `after_tool`, `on_message`.
Plugin memuat skill lewat `SkillIndex`, command lewat `CommandIndex`, MCP lewat map server,
dan hook lewat `nonius_plugin::hook_bridge::bridge` yang menghasilkan `nonius_config::HookConfig`.
Core memuat plugin dari `~/.nonius/plugins/` otomatis dan menambahkannya ke indeks skill/command
beserta server MCP dan hook.

## Marketplace

`marketplace.json` memetakan plugin ke sumber. Format array dan object keyed by name didukung:

```json
{
  "name": "demo-market",
  "plugins": [
    { "name": "demo", "version": "1.2.3", "source": "git+https://example.com/demo.git#v1.2.3", "description": "Demo" }
  ]
}
```

Sumber yang didukung: `git+URL` (opsional `#ref`/`?ref=`), `npx:package[@version]`, dan
`path:/direktori`. `owner/repo` diperluas ke `https://github.com/owner/repo.git`.

Perintah:

- `nonius plugin install <spec> [--yes]` — instal dari `name@marketplace`, git URL, `npx:`, atau path lokal.
- `nonius plugin list` — daftar plugin terpasang dari `nonius.lock`.
- `nonius plugin uninstall <name>` — hapus direktori plugin dan entri lock.
- `nonius plugin marketplace add <name> <path>` — simpan index dari direktori/file `marketplace.json`.
- `nonius plugin marketplace list` — tampilkan katalog, termasuk pin katalog remote.
- `nonius plugin marketplace remove <name>` — hapus katalog tersimpan.

Instalasi remote menuntut `--yes` karena dapat menjalankan kode; path lokal tidak. Git di-clone
dan revisi disimpan di lock; `npx` memakai `npm pack` + `tar` (perlu Node/npm dan `tar`);
path disalin tanpa `.git`. Semua instalasi tervalidasi lewat `Plugin::load` sebelum masuk
`~/.nonius/plugins/<nama>`; lock tersimpan di `~/.nonius/nonius.lock`. Uninstall menghapus plugin
dan entri lock.

### Marketplace Git terverifikasi

Pratinjau katalog sebelum registrasi, lalu instal hanya plugin yang sudah diperiksa.

```sh
nonius plugin marketplace preview 'https://example.com/catalog.git#<commit>'
nonius plugin marketplace add demo 'https://example.com/catalog.git#<commit>' --yes
nonius plugin install demo-plugin@demo --yes
```

Ganti `<commit>` dengan hash Git SHA-1 lengkap (40 digit heksadesimal). Katalog remote memakai
`marketplace.json` di akar repo dan setiap `source` plugin berbentuk
`https://example.com/plugin.git#<commit>`. Pratinjau hanya membaca katalog pada pin itu dan
menampilkan sumber serta commit tiap plugin. Instalasi memverifikasi commit plugin dan mencocokkan
nama serta versi manifest dengan katalog. Pin memverifikasi konten terhadap commit pilihan pengguna.
Tinjau repo dan commit penerbit sebelum menyetujui instalasi.

## MCP

Daftarkan server stdio atau Streamable HTTP di `[mcp.servers.<nama>]`. Server stdio
berjalan di sandbox. Jalankan `nonius mcp test <server>` untuk menguji koneksi dan melihat
daftar tool. [Konfigurasi dan OAuth](CONFIGURATION.md#tes-koneksi-dan-oauth)

## Custom tool

Di `nonius.toml`: `[[tools]] name/description/command/input_schema`. Command dijalankan langsung
sebagai program + argumen (bukan shell), placeholder harus berada di `input_schema` dan `required`,
dan tool mewarisi permission/sandbox/timeout seperti tool `shell`. Contoh lengkap: `examples/nonius.toml`
dan bagian “Custom tools dari konfigurasi” di `docs/CONFIGURATION.md`. Periksa definisi dengan
`nonius tools list` tanpa memulai model.