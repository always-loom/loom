# Konfigurasi

Loom memuat konfigurasi global dari `~/.loom/config.toml`, konfigurasi proyek dari
`./loom.toml`, dan environment proyek dari `./.env`. `LOOM_HOME` dapat mengganti direktori
global di semua OS.

Jalankan `loom setup` untuk memilih preset provider (OpenAI, Anthropic, Google Gemini, Ollama,
endpoint Custom kompatibel OpenAI, atau `custom-anthropic` untuk proxy kompatibel Anthropic),
memasukkan endpoint kustom bila perlu dan API key (kecuali Ollama), lalu memilih model dari
daftar yang terdeteksi otomatis. Wizard menulis `~/.loom/config.toml` beserta pengaturan opsional sebagai komentar. Jalankan
`loom setup --model <id>` untuk membuat `loom.toml` Ollama di proyek tanpa prompt.

Gunakan `loom provider` untuk mengelola provider pada konfigurasi yang sudah ada:

- `loom provider add` (interaktif atau non-interaktif dengan `--provider`, `--endpoint`, `--id`,
  `--model`, `--key-stdin`, `--key-env`):
  ```bash
  loom provider add --provider custom --endpoint https://router.example/v1 --key-stdin --model <id>
  ```
- `loom provider list`: daftar provider tersimpan beserta endpoint dan sumber autentikasi.
- `loom provider test <id>`: cek konektivitas dan autentikasi ke endpoint daftar model provider.
- `loom provider remove <id>`: hapus provider beserta model miliknya.

Gunakan `loom model` untuk mengelola model yang terdaftar:

- `loom model list`: daftar model tersimpan beserta penanda `*` pada model aktif.
- `loom model default <id>`: tetapkan `default_model` di konfigurasi.
- `loom model remove <id>`: hapus entri model dari konfigurasi.

Gunakan `loom config --schema` untuk mencetak JSON Schema Draft-07 (`config.toml` / `loom.toml`)
untuk autocomplete dan validasi editor.

Endpoint daftar model per protokol:

| Protokol | Endpoint daftar model |
|---|---|
| OpenAI / Custom | `GET {base}/models` |
| Anthropic | `GET {base}/v1/models?limit=1000` |
| Google Gemini | `GET .../v1beta/models?pageSize=1000` (atau `{base}/models` untuk endpoint kustom) |
| Ollama | `GET {base}/api/tags` |

Aturan normalisasi base URL dan model:
- Endpoint default (OpenAI `https://api.openai.com/v1`, Anthropic `https://api.anthropic.com`,
  Ollama `http://localhost:11434/v1`) tidak ditulis ke `base_url` saat memakai nilai bawaan.
- Endpoint Gemini yang diisi pengguna harus endpoint kompatibel OpenAI (mis.
  `https://gateway.example/v1`); endpoint native `.../v1beta` tidak dipakai adapter chat.
- Model non-chat (`embedding`, `tts`, `whisper`, `transcribe`, `dall-e`, `moderation`, `image`,
  `audio`, `realtime`) disaring dari daftar OpenAI; Gemini hanya mengambil `generateContent`.
- Provider Custom memakai slug host sebagai ID (mis. `custom-api-example-com`), kecuali
  ditentukan lewat `--id`; konflik endpoint berbeda pada ID yang sama ditolak.
- Key disimpan di OS keyring secara default atau memakai `api_key_env` bila memilih env; key
  tidak pernah ditulis ke TOML, dan `--key-env` menghapus `api_key_keyring`.
- Perintah gagal sebelum menulis bila model/provider bertabrakan atau `LOOM_PROVIDER`/profil
  memaku provider lain; `LOOM_MODEL`/`default_model` proyek yang menunjuk model lain memberi
  peringatan.

Setup membuat `.env.example` di proyek jika berkas itu belum ada. Salin ke `.env`
untuk mengisi variabel yang diperlukan. Nilai kosong memakai pilihan dari TOML
atau membiarkan kredensial terkait belum diisi. Berkas yang sudah ada dipertahankan.
Untuk provider cloud, wizard memakai key dari environment proses atau penyimpanan
kredensial OS bila tersedia. Kamu bisa menyimpan key baru di penyimpanan kredensial
OS atau menekan Enter untuk mengisi key nanti. Provider cloud yang memerlukan key
baru bisa dipakai setelah key tersedia.

`loom resume` menampilkan sesi tersimpan di
workspace dan `loom resume <id>` membukanya di REPL. `loom update` memasang versi
rilis stabil terbaru setelah memverifikasi checksum dan menampilkan tautan catatan rilis.

## Presedensi

Nilai digabung bertingkat dengan urutan dari prioritas rendah ke tinggi:

1. `~/.loom/config.toml`
2. `./loom.toml`
3. `./.env`
4. environment proses

Untuk konfigurasi TOML, tabel digabung secara rekursif; nilai atau tabel model/provider yang
didefinisikan proyek mengganti nilai global dengan nama yang sama. Environment proses
mengalahkan nilai `.env`. Variabel `LOOM_PROFILE`, `LOOM_MODEL`, dan `LOOM_PROVIDER` memilih
profil/model/provider aktif. `.env` dibaca tanpa mengubah environment proses.

## Contoh

```toml
version = 1
active_profile = "work"
default_model = "claude-sonnet"

[providers.anthropic]
base_url = "https://api.anthropic.com"
api_key_env = "ANTHROPIC_API_KEY"

[models.claude-sonnet]
provider = "anthropic"
context_window = 200000
max_output = 8192
input_usd_per_mtok = 3.0
output_usd_per_mtok = 15.0
cache_read_usd_per_mtok = 0.3
cache_write_usd_per_mtok = 3.75
supports_images = true
supports_pdf = true
supports_tools = true

[profiles.work]
provider = "anthropic"
model = "claude-sonnet"
```

Harga dinyatakan dalam USD per satu juta token. Nilai harga boleh dihilangkan jika tidak
diketahui; Loom tidak mengisi harga model secara otomatis. API key tidak ditulis di TOML:
`api_key_env` menunjuk ke nama variabel yang nilainya diambil dari `.env` atau environment
proses. Debug konfigurasi meredaksi nilainya.

Adapter `anthropic` memakai Anthropic Messages. Adapter `openai` memakai endpoint OpenAI.
Adapter `gemini` memakai endpoint OpenAI-compatible Gemini dan memerlukan API key,
misalnya melalui `api_key_env = "GEMINI_API_KEY"` di `[providers.gemini]`.
Adapter `ollama` memakai `http://localhost:11434/v1` secara bawaan. Provider
`openai-compatible` dan provider kustom memerlukan `base_url`.

Setiap entri `[models.<id>]` memerlukan `provider`. `context_window` dan `max_output` memiliki
default konservatif, dan keduanya harus lebih besar dari nol dengan `max_output` tidak melebihi
`context_window`. Harga harus finite dan non-negatif. Profil dapat menentukan `provider` dan
`model`; model yang dipilih saat startup harus tersedia di tabel `[models]`.

### Pemilihan model dan provider

Loom memilih adapter berdasarkan `provider` pada entri model. `LOOM_MODEL` yang memilih model
berbeda dari pilihan profil atau `default_model` memakai provider dari model tersebut.
`LOOM_PROVIDER` tetap berlaku sebagai pilihan eksplisit dan harus cocok dengan entri model.

TUI `/model` memakai provider dari model yang dipilih untuk sesi aktif, dan `/resume` memakai
model yang tercatat di sesi. Untuk ID versi yang belum terdaftar secara eksplisit, router mencari
metadata dengan prefiks terpanjang dan tetap mengirim ID versi tersebut ke provider. Adapter
dibuat saat pertama dipilih dan dipakai bersama oleh model-model dengan ID provider yang sama.
TUI memeriksa dukungan lampiran dari model dan adapter sesi aktif.

### Provider cadangan

Tambahkan `fallback_models` pada model utama untuk mengizinkan pengiriman ulang request ke
model cadangan yang terdaftar di `[models]`. Daftar di bawah mencoba `claude-backup` lebih dulu,
lalu `local-backup`.

```toml
[models.primary]
provider = "openai"
fallback_models = ["claude-backup", "local-backup"]
```

Setiap ID harus unik dalam daftar dan merujuk ke entri model lain. Konfigurasi bawaan memakai
daftar kosong. Untuk model yang memiliki daftar cadangan, Loom dapat berpindah setelah retry
adapter habis atau stream terputus sebelum event pertama. Fallback berlaku untuk kegagalan
jaringan dan status HTTP yang dapat diulang, termasuk 429 dan 503. Pembatalan, penolakan
pemeriksaan outbound, dan error permanen seperti 401 langsung menghentikan percobaan.

Loom melewati cadangan dengan adapter yang tidak tersedia, kapabilitas yang belum mencukupi,
atau estimasi konteks yang terlalu kecil. Riwayat, tool, serta lampiran yang disetujui ikut
terkirim ke provider cadangan. Batas token keluaran disesuaikan dengan kemampuan model cadangan
dan ruang konteks yang diperkirakan. Daftar cadangan milik model cadangan tidak diikuti.

Setiap request LLM berikutnya kembali mencoba model utama sesi. CLI dan TUI menampilkan
perpindahan, dan keluaran JSON menyertakan event `provider_fallback`. Catatan penggunaan
token memakai ID model yang mengirim stream.

### Prompt caching

Tetapkan `prompt_cache = true` di entri provider untuk mengaktifkan dukungan cache pada
semua model yang memakai adapter tersebut, termasuk saat fallback. Nilai bawaan Loom adalah
`false`.

```toml
[providers.anthropic]
api_key_env = "ANTHROPIC_API_KEY"
prompt_cache = true

[providers.openai]
api_key_env = "OPENAI_API_KEY"
prompt_cache = true
```

Untuk Anthropic Messages, Loom meminta caching otomatis dengan `cache_control` bertipe
`ephemeral`. Provider menentukan prefiks yang dapat disimpan dan dipakai ulang. Jika memakai
endpoint Anthropic kustom, pastikan endpoint mendukung `cache_control` pada level request.
[Dokumentasi Anthropic](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)

OpenAI menentukan cache secara otomatis untuk model yang mendukungnya. Pada adapter OpenAI,
`prompt_cache = true` meminta statistik pemakaian di akhir stream, termasuk token baca dan
tulis cache bila dilaporkan. Endpoint OpenAI-compatible atau Ollama yang memakai opsi ini
perlu mendukung `stream_options.include_usage`.
[Dokumentasi cache OpenAI](https://developers.openai.com/api/docs/guides/prompt-caching)
[Dokumentasi streaming OpenAI](https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events)

Cache dikelola oleh provider. Loom mencatat statistiknya di usage sesi, menampilkannya di TUI
saat dilaporkan, dan menyertakan `cache_read_tokens` serta `cache_write_tokens` di event
`usage` pada keluaran JSON. Harga cache memakai `cache_read_usd_per_mtok` dan
`cache_write_usd_per_mtok` per model jika tersedia, dengan harga input biasa sebagai nilai
pengganti.

Berkas tanpa `version` dimigrasikan dari versi 0 ke versi 1 saat dimuat. Versi yang lebih baru
ditolak dengan pesan untuk memperbarui Loom. Berkas yang tidak ada dianggap opsional; TOML
yang rusak, versi tidak valid, profil/model yang tidak ditemukan, dan nilai yang tidak valid
dilaporkan sebagai error konfigurasi.

## Tool sesi dan web

`todo` menyimpan daftar tugas di memori selama sesi agent aktif. Daftarnya kosong
ketika sesi dibuka kembali. `read_media` mengekstrak teks dari PDF, Word, spreadsheet,
CSV, dan berkas teks yang dapat dibaca sesuai kebijakan workspace.

Tool `web_fetch` dan `web_search` memerlukan sandbox `full`. `web_fetch` hanya
mengambil teks atau JSON melalui HTTPS di port 443, menolak tujuan DNS nonpublik,
dan berhenti saat server meminta pengalihan.

`web_search` memakai API pencarian melalui environment proses. Browser pengguna
bebas dipilih.

| Provider | API key | Pilihan eksplisit |
| --- | --- | --- |
| Brave Search | `BRAVE_SEARCH_API_KEY` | `LOOM_WEB_SEARCH_PROVIDER=brave` |
| Firecrawl Search | `FIRECRAWL_API_KEY` | `LOOM_WEB_SEARCH_PROVIDER=firecrawl` |

Jika pilihan provider kosong, Loom memilih Brave saat key Brave tersedia dan
memilih Firecrawl saat hanya key Firecrawl yang tersedia. Tool absen jika kedua
key kosong. Pilihan eksplisit memerlukan key provider tersebut. Setiap kueri
dikirim hanya ke provider terpilih. [Dokumentasi Firecrawl Search](https://docs.firecrawl.dev/api-reference/endpoint/search)

## Sandbox dan server MCP

```toml
[sandbox]
policy = "workspace-write" # "read-only" | "workspace-write" | "full"

[mcp.servers.filesystem]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
env = { LOG_LEVEL = "warn" }
cwd = "."

[mcp.servers.remote]
url = "https://mcp.example.com/mcp"
headers = { "X-Tenant" = "acme" }
bearer_token_env = "EXAMPLE_MCP_TOKEN"

[mcp.servers.local]
command = "./tools/my-mcp-server"
enabled = false
```

`sandbox.policy` berlaku untuk tool `shell` dan server MCP stdio (subprocess). Server MCP HTTP
berjalan sebagai client di dalam proses Loom, sehingga policy sandbox tidak membungkusnya dan
`read-only` tidak memblokir jaringannya; ringkasan approval menyatakan batas ini secara eksplisit.
Default `workspace-write`; `read-only`
menolak penulisan dan jaringan, sedangkan `full` menonaktifkan sandbox OS secara sengaja (tampil
sebagai peringatan di `loom doctor`). Pada Linux Landlock membatasi filesystem serta TCP/UDP;
`workspace-write` **menolak jaringan**, sehingga `npx -y ...` yang mengunduh paket hanya berhasil
dengan `policy = "full"` atau setelah paket tersedia lokal. macOS memakai Seatbelt dan Windows
hanya path policy + approval; lihat `docs/PLATFORMS.md`.

`[mcp.servers.<nama>]` menerima tepat satu transport: `command` (+ `args`, `env`, `cwd`) untuk
subprocess stdio, atau `url` untuk server remote Streamable HTTP (+ `headers` statis dan
`bearer_token_env`). Nilai yang berasal dari transport lain ditolak saat load, bukan diabaikan.
`bearer_token_env` berisi **nama** variabel; token dibaca dari `.env`/environment proses saat
konfigurasi dimuat dan tidak bisa ditulis langsung di TOML. Query string pada `url` tidak pernah
ditampilkan utuh, dan nilai header/token tidak pernah dicetak. Header `Accept`, `Mcp-Session-Id`,
`Mcp-Protocol-Version`, `Last-Event-Id`, nama yang hanya berbeda kapitalisasi, serta kombinasi
header `Authorization` dengan `bearer_token_env` ditolak. `http://` ke host non-loopback yang membawa token/header memunculkan Warning di `loom doctor` (bukan error load).

### OAuth interaktif

Server remote yang memakai OAuth (bukan header/bearer statis) dipakai lewat dua perintah eksplisit:

```
loom mcp login <server>
loom mcp logout <server>
```

`login` menvalidasi server, membuka browser (best-effort; URL selalu dicetak bila browser tidak
terbuka), menunggu callback di loopback episodik (batas 5 menit, Ctrl-C membatalkan tanpa
menyimpan kredensial), lalu menukar kode dan menyimpan token. Alur memakai authorization code +
PKCE S256 dan Dynamic Client Registration (DCR); server yang mewajibkan client pra-terdaftar
belum didukung. `logout` menghapus kredensial dan bersifat idempoten.

OAuth berlaku untuk server `url` yang tidak punya `bearer_token_env`, token statis, atau header
`Authorization`, dan memakai `https://` atau `http://` ke host loopback (`localhost`,
`*.localhost`, IP loopback). Server stdio, server bearer/header statis, dan `http://` non-loopback
ditolak saat login dengan alasan yang jelas. `enabled = false` tidak menghalangi login; kredensial
disimpan untuk dipakai bila server diaktifkan.

Kredensial disimpan per server sebagai file JSON 0600 di direktori 0700 Unix di
`<LOOM_HOME>/mcp-oauth/` (nama file di-encode hex), ditulis atomik. File menyimpan URL server,
issuer OAuth, dan token; token tidak pernah di TOML, `.env`, atau argumen CLI, dan tidak dicetak
di output/error/Debug. Saat load, kredensial hanya dipakai bila URL dan issuer OAuth masih sama
dengan metadata terbaru; mismatch menghapus kredensial lama. Setelah login, `loom exec`, REPL, dan
TUI memakai token itu otomatis, termasuk refresh otomatis bila ada refresh token; token yang
ditolak memicu pesan `MCP server '<server>' requires authentication; run 'loom mcp login <server>'`.
Dua proses Loom yang me-refresh token yang sama diserialkan lewat lock file. Windows memakai ACL
profil pengguna (bukan keyring OS); perilaku native macOS/Windows belum diverifikasi.

### Skills

Skill ditulis sebagai `SKILL.md` di `~/.loom/skills/<nama>/SKILL.md` atau
`./.loom/skills/<nama>/SKILL.md`; skill proyek menimpa skill global dengan nama sama. Hanya
`name` dan `description` (opsional `disable-model-invocation`) masuk prompt; isi dimuat saat
relevan lewat tool `skill` atau `loom skills load <nama>`.

```
---
name: ringkas
description: Kapan skill ini dipakai.
---

Instruksi skill...
```

Dengan `disable-model-invocation: true`, skill tetap terlihat di `loom skills list` tetapi tidak
masuk prompt model dan tidak bisa dimuat lewat tool `skill`; gunakan untuk manual-only. Skill yang
rusak (frontmatter tidak valid, body kosong, field unknown) dilewati dengan warning di
`loom skills list` dan tidak menggagalkan sesi. Isi skill adalah instruksi dari filesystem, bukan kode
yang dijalankan Loom; skill dari repo pihak ketiga tetap perlu ditinjau.

Field lain pada `[mcp.servers.<nama>]`: `enabled` (default `true`), `command` (wajib untuk stdio),
`args`, `env`, dan `cwd`. Nama server tidak boleh kosong atau mengandung karakter kontrol; nama
`env` harus valid dan nilainya tidak pernah dicetak (Debug meredaksinya). `command` relatif tanpa
pemisah dicari lewat `PATH` (Windows: `PATHEXT`, mis. `npx.cmd`), sedangkan command relatif dengan
pemisah diselesaikan terhadap akar workspace. `cwd` relatif juga diselesaikan terhadap akar
workspace dan harus ada; default-nya akar workspace. `env` ditambahkan ke environment yang
diwarisi proses.

Server MCP **tidak** dijalankan saat Loom start. Pada mode Build, server aktif dijalankan saat
turn pertama membutuhkannya dan setiap server meminta approval sekali dengan ringkasan command,
args, cwd, backend sandbox, dan nama kunci `env` (bukan nilainya). Penolakan atau kegagalan start
tidak dicoba ulang selama proses Loom hidup; bila server berhenti, tool-nya ditarik dan statusnya
menjadi gagal tanpa auto-restart. Mode Plan tidak pernah menjalankan server. Hasil tool MCP
diperlakukan sebagai data eksternal yang tidak tepercaya dan dipotong ke `max_output_bytes`.

## Custom tools dari konfigurasi

Definisi tool lokal ditulis sebagai tabel `[[tools]]` di `loom.toml` proyek atau
`~/.loom/config.toml`:

```toml
[[tools]]
name = "deploy"
description = "Deploy ke environment yang diberikan"
command = "./scripts/deploy.sh {env}"
input_schema = '''
{"type":"object","properties":{"env":{"type":"string"}},"required":["env"]}
'''
```

| Field | Wajib | Isi |
|---|---|---|
| `name` | ya | `[A-Za-z0-9_]+`, unik, tidak menimpa tool bawaan |
| `description` | ya | Teks ringkas untuk model; tidak kosong |
| `command` | ya | Program + argumen dengan aturan quoting shell sederhana; placeholder `{name}` |
| `input_schema` | ya | JSON object (dalam string); root `type: "object"` |

Command dijalankan langsung sebagai program + argumen, **bukan** melalui shell: tidak ada pipe,
redirect, glob, ekspansi variabel, atau operator shell. Untuk kebutuhan itu, tulis script lalu
jadikan program-nya. Placeholder harus ada di `properties` dan `required`; nilai hanya string,
number, atau boolean dan tidak di-split ulang. Program relatif dengan pemisah diselesaikan dari
akar workspace; nama tanpa pemisah dicari lewat `PATH` proses anak. Tool ini mewarisi permission,
sandbox, timeout, batas output, dan pembatalan dari `ToolContext`; exit non-zero adalah output,
bukan error tool.

`input_schema` memakai subset JSON Schema: `type`, `properties`, `required`,
`additionalProperties`, `enum`, `const`, batas number/string/array/object, `pattern`, `items`,
`minItems`/`maxItems`, dan `uniqueItems`. `$schema`, `title`, `description`, `default`, dan
`examples` diizinkan sebagai anotasi. Keyword lain (`$ref`, `oneOf`, `format`, dll.) ditolak saat
load agar skema tidak lolos tanpa validasi. Skema atau placeholder yang tidak konsisten juga
ditolak saat load. Definisi global dan proyek digabung seperti konfigurasi lain; array `[[tools]]`
diganti (bukan digabung) saat proyek mendefinisikan tool.

Tool custom muncul di prompt mode Build seperti tool bawaan, tersedia untuk `loom tools list`, dan
tidak butuh plugin atau jaringan. `loom tools list` menampilkan nama, deskripsi, dan schema semua
tool registry tanpa memulai model atau sesi. Tool custom tidak menggagalkan `loom doctor`; pemeriksaan
eksekusi command dioptimalkan nanti.

## Hooks

Definisi hook ditulis sebagai array tabel `[[hooks]]` di `loom.toml` proyek atau
`~/.loom/config.toml`:

| Field | Default | Isi |
|---|---|---|
| `event` | — | `session_start`, `before_tool`, `after_tool`, atau `on_message` |
| `command` | — | Perintah shell; payload hook dikirim sebagai JSON di stdin |
| `match` | semua | Untuk event tool: nama tool atau pola glob dipisah `|` (mis. `write|edit`); kosong = semua tool |
| `enabled` | `true` | false melewati hook tanpa menjalankannya |
| `timeout_ms` | `10000` | Batas waktu proses |

`before_tool` gagal (exit non-zero atau timeout) memblokir tool tersebut; tool berikutnya tetap
bisa berjalan setelah hasil error `blocked by hook` tersimpan. `session_start`, `after_tool`, dan
`on_message` tidak memblokir turn; kegagalan hook dicatat sebagai event error. Payload memuat
`event`, `session_id`, `turn_id` (bila ada), `tool` (event tool), `input` (argumen tool), `result`
dan `is_error` (event `after_tool`), serta `message` untuk `on_message`. Output stdout/stderr
dibatasi agar tidak menumpuk ke konteks model. Contoh:

```toml
[[hooks]]
event = "before_tool"
command = "./hooks/guard.sh"
match = "write|edit"
timeout_ms = 5000
```

## Custom commands dari berkas Markdown

Command kustom berada di `~/.loom/commands/<nama>.md` dan `./.loom/commands/<nama>.md`;
command proyek menimpa global dengan nama sama. Berkas memakai frontmatter
`description` dan opsional `argument-hint`; isi di bawah frontmatter adalah prompt yang
diekspansi sebelum dikirim ke model:

```markdown
---
description: Review perubahan yang diminta
argument-hint: "[path]"
---

Review $ARGUMENTS untuk blocker rilis.
```

Ekspansi mendukung `$ARGUMENTS`/`${ARGUMENTS}` (semua argumen), `$1`–`$9` (argumen ke-n,
kosong bila kurang), dan `$0` hanya sebagai literal. Command yang butuh argumen dan dipanggil
tanpa argumen menghasilkan error jelas. Jalankan dengan `/nama argumen`; daftar/isi command
tanpa model: `loom commands list` dan `loom commands load <nama>`. Command tetap masuk ke
`resolve_input`, jadi TUI dan REPL sama; command yang tidak dikenali menampilkan daftar command
kustom yang tersedia.

## Plugin dan marketplace

Lihat `docs/EXTENSIONS.md` untuk manifest lengkap. Ringkasnya: plugin disimpan di
`~/.loom/plugins/<nama>` dengan lock di `~/.loom/loom.lock`; indeks marketplace disimpan di
`~/.loom/marketplaces/<name>.json`. Core memuat plugin otomatis saat startup dan menggabungkan
skill, command, server MCP, serta hook-nya. Sumber remote (git/npx) memerlukan `--yes`;
path lokal tidak. `npx` membutuhkan Node/npm dan `tar`; git memerlukan Git di `PATH`.

## Perintah CLI

- `loom config` menampilkan pilihan aktif, model/provider terdaftar, lokasi berkas konfigurasi, dan daftar tool custom.
- `loom auth` melaporkan ketersediaan kredensial tanpa menampilkan nilainya. Subperintah
  `store`, `login`, dan `remove` mengelola entri keyring OS.
- `loom doctor` memeriksa konfigurasi, direktori data, pola secret umum, dan batas sandbox platform.
- `loom exec "tugas"` dan `loom-exec "tugas"` menjalankan satu turn. Gunakan
  `loom exec --stdin --output-format stream-json < tugas.txt` untuk prompt multiline UTF-8
  dengan batas 1 MiB. Keluaran bisa berupa teks, `json`, atau `stream-json`.
  Saat stdin berasal dari pipe atau file, permintaan persetujuan tool ditolak otomatis.
- `loom memory list` menampilkan ID dan isi catatan workspace aktif, dari yang terbaru.
  `loom memory forget <id>` menghapus catatan dari memori. Salinan yang sudah tersimpan dalam
  riwayat sesi mengikuti aturan penyimpanan sesi.

Untuk menyimpan catatan, minta agent mengingat fakta atau preferensi proyek. Tool `memory`
menampilkan isi catatan saat meminta persetujuan, termasuk ketika sandbox memakai `full`.
Di TUI, gunakan panah atas atau bawah bila isi dialog melebihi tinggi layar.
Nama `memory` dicadangkan untuk tool bawaan ketika memori tersedia.
Sandbox `read-only` menolak penyimpanan oleh agent. Memori dibuat saat catatan pertama disimpan di
`<LOOM_HOME>/memory.sqlite3` dan dikelompokkan berdasarkan path kanonik workspace. Satu workspace
menyimpan sampai 64 catatan, masing-masing satu baris dengan maksimal 512 byte UTF-8. Catatan yang
sama memakai ID yang sudah ada. Setiap turn sesi utama dapat memakai delapan catatan terbaru
sebagai konteks untuk model yang sedang aktif. Simpan informasi yang memang boleh dikirim ke model.

## Security

```toml
[security]
audit_log = true
max_session_cost_usd = 1.00
```

**Deteksi secret.** Loom memeriksa pesan, argumen dan hasil tool, skema tool, serta metadata
dan teks mentah yang terlihat dalam lampiran sebelum request dikirim ke provider. Pemindai
mencocokkan pola kredensial umum serta nilai API key provider dan bearer token MCP dari
konfigurasi sepanjang minimal delapan byte. Input pengguna yang terdeteksi ditolak sebelum
ditulis ke sesi. Hasil tool yang terdeteksi bisa tetap ada di riwayat lokal. Deteksi lampiran
menggunakan byte yang tersedia, dengan cakupan terbatas untuk gambar dan dokumen terkompresi.

**Audit log.** Default `audit_log = true` menulis JSON Lines ke `<LOOM_HOME>/audit.jsonl`.
Setiap tool call agent memiliki ID audit lokal, ID sesi dan turn, nama tool terdaftar, waktu,
serta hasil seperti `started`, `succeeded`, `blocked`, `failed`, atau `cancelled`.
Payload yang disimpan terbatas pada metadata tersebut. Jika catatan awal gagal ditulis,
eksekusi tool diblokir. Jika penulisan hasil gagal setelah tool berjalan, Loom melaporkan error
pada turn tersebut.

**Batas biaya.** `max_session_cost_usd` opsional dan menerima angka positif yang finite.
Loom mencadangkan perkiraan biaya sebelum request dikirim, termasuk untuk compaction dan setiap
perpindahan ke model cadangan. Model harus memiliki harga input serta output di konfigurasi.
Sesi induk dan subagent berbagi anggaran. Cadangan disimpan di SQLite bersama catatan sesi,
sehingga pemeriksaan tetap berlaku setelah resume dan pada request paralel.

Usage yang dikonfirmasi menggantikan cadangan. Jika provider gagal, stream terputus, atau
usage akhir tidak tersedia, cadangan yang belum terkonfirmasi tetap dihitung. Biaya memakai
perkiraan token prompt, batas token keluaran, dan harga cache bila tersedia. Untuk request
dengan media, perhitungan mencadangkan seluruh jendela konteks sebagai input. Perkiraan ini
membatasi pengiriman request baru. Token aktual dan penagihan retry internal provider dapat
berbeda dari perkiraan.
