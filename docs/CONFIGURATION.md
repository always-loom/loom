# Konfigurasi

Loom memuat konfigurasi global dari `~/.loom/config.toml`, konfigurasi proyek dari
`./loom.toml`, dan environment proyek dari `./.env`. `LOOM_HOME` dapat mengganti direktori
global di semua OS.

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

Adapter bawaan: `anthropic` memakai Anthropic Messages; `openai` memakai endpoint
OpenAI; `ollama` memakai endpoint lokal `http://localhost:11434/v1` bila `base_url`
tidak diisi; `openai-compatible` dan provider kustom memakai protokol kompatibel
OpenAI dan memerlukan `base_url`.

Setiap entri `[models.<id>]` memerlukan `provider`. `context_window` dan `max_output` memiliki
default konservatif, dan keduanya harus lebih besar dari nol dengan `max_output` tidak melebihi
`context_window`. Harga harus finite dan non-negatif. Profil dapat menentukan `provider` dan
`model`; model terpilih harus tersedia di tabel `[models]`.

Berkas tanpa `version` dimigrasikan dari versi 0 ke versi 1 saat dimuat. Versi yang lebih baru
ditolak dengan pesan untuk memperbarui Loom. Berkas yang tidak ada dianggap opsional; TOML
yang rusak, versi tidak valid, profil/model yang tidak ditemukan, dan nilai yang tidak valid
dilaporkan sebagai error konfigurasi.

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
header `Authorization` dengan `bearer_token_env` ditolak. `http://` ke host non-loopback yang
membawa token/header memunculkan Warning di `loom doctor` (bukan error load).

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

## Perintah CLI

- `loom config` menampilkan pilihan aktif, model/provider terdaftar, dan lokasi berkas konfigurasi.
- `loom auth` hanya melaporkan apakah variabel API key yang dirujuk tersedia; ia tidak mencetak atau
  menyimpan nilai key. Keyring/OAuth belum tersedia.
- `loom doctor` memeriksa konfigurasi, direktori data, pola secret umum, dan batas sandbox platform.
- `loom exec "tugas" --output-format json|stream-json` menjalankan satu turn; tanpa format, keluaran
  berupa teks. `stream-json` mengirim event satu objek per baris.

Scanner outbound memblokir beberapa pola token/private key umum secara fail-closed, tetapi heuristik
ini tidak menjamin semua secret terdeteksi. Audit log dan batas biaya belum tersedia.
