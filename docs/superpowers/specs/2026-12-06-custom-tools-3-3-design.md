# Desain 3.3 — custom tools dari konfigurasi

Tanggal: 6 Desember 2026
Status: selesai 6 Desember 2026
Roadmap: Fase 3 (sub-iterasi 3.3)
Prasyarat: 3.1a–3.2 selesai.

## Tujuan

Mengizinkan proyek/global mendefinisikan tool sendiri tanpa plugin:

```toml
[[tools]]
name = "deploy"
description = "Deploy aplikasi ke environment yang diberikan"
command = "./scripts/deploy.sh {env}"
input_schema = """
{
  "type": "object",
  "properties": {
    "env": {"type": "string", "enum": ["staging", "production"]}
  },
  "required": ["env"],
  "additionalProperties": false
}
"""
```

Tool muncul di registry dan prompt mode Build seperti tool bawaan. Model memanggilnya dengan
JSON object sesuai `input_schema`; Nonius memvalidasi argumen, lalu menjalankan command sebagai
proses terpisah di workspace dengan approval, sandbox, batas output, timeout, dan pembatalan
yang sama dengan tool `shell`.

## Batasan

- Hanya definisi lokal di config global/proyek. Tanpa plugin, marketplace, URL jarak jauh, atau
  install otomatis.
- Command dijalankan langsung sebagai program + argumen, **bukan** melalui shell. Tidak ada
  pipe, redirect, glob, ekspansi variabel, atau operator shell. Untuk kebutuhan itu, tulis
  script lalu jadikan program-nya.
- `input_schema` adalah JSON object dalam string; dukungan dibatasi pada subset yang didokumentasi
  di bawah. Skema dengan keyword yang tidak didukung gagal saat load, bukan lolos tanpa validasi.
- Satu tool satu command. Tidak ada `working_directory`, `env`, `timeout`, atau batas output
  per tool di 3.3; semuanya mengikuti `ToolContext`/config proses.
- Nama tool harus unik dan tidak boleh menimpa tool bawaan.

## Format config

`nonius.toml` (proyek) atau config global memuat array tabel `[[tools]]`:

| Field | Wajib | Isi |
|---|---|---|
| `name` | ya | `[A-Za-z0-9_]+`, tidak kosong, tidak menimpa tool bawaan |
| `description` | ya | Teks ringkas untuk model; tidak kosong |
| `command` | ya | Program + argumen dalam sintaks shell sederhana (quoting), dengan placeholder `{name}` |
| `input_schema` | ya | JSON object (dalam string) yang root-nya `type: "object"` |

Global dan proyek digabung seperti config lain; array `[[tools]]` **diganti** (bukan digabung)
saat proyek mendefinisikan tool. Jadi tool global hilang bila proyek punya `[[tools]]`.

`input_schema` ditulis sebagai string JSON agar dapat memuat array/object/keyword apa pun tanpa
syntax tabel TOML yang membingungkan. Gunakan literal multiline TOML (`"""..."""`) untuk
keterbacaan.

## Placeholder dan argv

- `command` dibagi dengan aturan quoting shell (`shlex`): `'...'` dan `"..."` mempertahankan
  spasi/tanda kutip; `\` escapes pada kutip ganda. Hasilnya `argv`.
- Setiap token dapat memuat placeholder `{name}`. `name` harus `[A-Za-z_][A-Za-z0-9_]*`.
- Placeholder harus ada di `properties` dan harus terdaftar di `required`. Value tidak
  di-split ulang: string dengan spasi tetap satu argumen. Hanya string, number, dan boolean
  boleh dipakai; object/array ditolak saat eksekusi.
- Placeholder tidak diproses ulang; value yang berisi `{x}` tidak dianggap placeholder.
- Token pertama setelah parsing adalah program. Path relatif yang memuat separator (`./script.sh`,
  `bin/tool`) diselesaikan dari workspace; nama tanpa separator dibiarkan untuk resolusi PATH
  proses anak. Program harus dapat dieksekusi (skrip butuh shebang dan bit executable).
- Untuk menampilkan command ke approval, setiap argumen di-quote ulang; value dari model tidak
  bisa memutus argumen karena substitusi terjadi setelah pemisahan argv.

## Subset JSON Schema yang didukung

Root harus object. Dukungan:

- `type`: string atau array string; `object`, `array`, `string`, `boolean`, `number`,
  `integer`, `null`.
- `properties`: object schema; `required`: array string; `additionalProperties`: `false` atau
  schema (default `true`).
- `enum`, `const`.
- Number: `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`.
- String: `minLength`, `maxLength` (hitung Unicode scalar), `pattern` (RE2 via `regex`).
- Array: `items` (satu schema atau array posisi), `minItems`, `maxItems`, `uniqueItems`.
- Object: `minProperties`, `maxProperties`.
- Anotasi yang diizinkan dan tidak divalidasi: `$schema`, `title`, `description`, `default`,
  `examples`.

Keyword lain (termasuk `$ref`, `$defs`, `definitions`, `oneOf`, `anyOf`, `allOf`, `if/then/else`,
`format`, `propertyNames`, `dependentRequired`) gagal load dengan pesan menyebut keyword dan path.
Ini mencegah skema yang secara diam-diam tidak divalidasi. `format` sengaja tidak didukung;
gunakan `pattern` bila perlu.

`additionalProperties: false` dengan `properties` wajib punya `properties` (kebalikan akan
dianggap kesalahan config), supaya tidak ada argumen tak terduga yang mengalir ke command.

## Eksekusi

Alor:

1. Validasi JSON arguments terhadap skema. Kesalahan mengembalikan `NoniusError::Tool` yang
   menyebut nama tool, field, dan alasan (mis. `missing required argument 'env'`).
2. Substitusi placeholder; tool yang placeholder-nya wajib tetapi tidak ada tidak mungkin
   lolos dari langkah 1 bila `required` konsisten.
3. `PermissionRequest::command(tool_name, display_command)` melalui `ToolContext`; permintaan
   approval sama seperti shell.
4. `SandboxLaunch::prepare` dengan policy workspace dari `ToolContext` (Landlock/Seatbelt/path
   policy), cwd workspace, stdin `null`, stdout/stderr piped.
5. Jalankan dalam `spawn_blocking` dengan runtime current-thread, kill process tree, timeout
   `context.command_timeout()`, pembatalan, dan batas `context.max_output_bytes()` per stream.
6. Output: stdout lalu stderr (dipisah baris bila perlu), lalu `[exit code: N]`; timeout
   menambahkan penanda; output dibulatkan ke batas dan ditandai `truncated` seperti tool shell.
   Exit non-zero adalah output, bukan error tool — model perlu melihat kode exit.
7. Error pembatalan/kesalahan proses/sandbox disebarkan sebagai `NoniusError`; permission denied
   dan timeout command menghasilkan output/exit code yang dapat dibaca model (perilaku shell
   dipakai sebagai acuan).

Tool custom menginherits environment proses Nonius, termasuk env bawaan; tidak ada pemindaian
secret tambahan di 3.3. Karena definisi config dipercaya, tool yang berjalan dapat membaca
file yang diizinkan sandbox; gunakan `sandbox.policy` dan approval sebagai kontrol.

## Prompt, CLI, dan diagnostik

- Tool custom muncul di `ToolRegistry` saat `CoreBuilder::build`, bersama tool bawaan dan
  `skill` bila ada. Tidak ada lazy loading: nama/description/schema ikut prompt mode Build.
- `nonius config` menampilkan daftar nama custom tool.
- `nonius tools list` menampilkan definisi (nama, description, schema) semua tool registry
  tanpa memulai model atau sesi, untuk memeriksa config sebelum menjalankan agent.
- `nonius doctor` tetap memeriksa config/provider/session; custom tool yang command-nya tidak
  ada tidak menggagalkan doctor di 3.3 (pemeriksaan eksekusi dioptimalkan nanti).

## Tes

Unit/integration `nonius-custom_tools`:
- parse config: valid, name invalid/dup, description kosong, command kosong, schema bukan
  object/JSON rusak, placeholder tidak dikenal, placeholder wajib tidak ada, `additionalProperties`
  tanpa `properties`, unsupported keyword.
- schema: required/type (termasuk array type), additionalProperties false/schema, enum/const,
  number bounds/multipleOf, string length/pattern, array items/min/max/unique, object
  min/max properties, kasus valid dan invalid.
- runner: substitusi quoting dan nilai spasi, program relatif, schema ditolak sebelum eksekusi,
  output/exit non-zero, permission approval, timeout, pembatalan, sandbox (Linux).
- config: `[[tools]]` di-parse, invalid ditolak, array proyek mengganti global.
- core: `CoreBuilder::tool_registry` memuat custom tool dan menolak nama bentrok; agent integration
  (Unix) menjalankan script yang menulis file dari argumen tool dan membaca hasilnya.
- CLI: parsing `nonius tools list`.

## OS

- Logika pure/parser/schema diuji di Linux.
- Eksekusi command diuji dengan `/bin/sh`/script di Linux; path `Windows` memakai path policy
  dan approval, belum dijalankan native. `just platforms` memastikan komitmen compile ke
  Windows GNU/dua macOS. Perilaku native macOS/Windows tetap menunggu CI 3 OS.
