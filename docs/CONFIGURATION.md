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

## Perintah CLI

- `loom config` menampilkan pilihan aktif, model/provider terdaftar, dan lokasi berkas konfigurasi.
- `loom auth` hanya melaporkan apakah variabel API key yang dirujuk tersedia; ia tidak mencetak atau
  menyimpan nilai key. Keyring/OAuth belum tersedia.
- `loom doctor` memeriksa konfigurasi, direktori data, pola secret umum, dan batas sandbox platform.
- `loom exec "tugas" --output-format json|stream-json` menjalankan satu turn; tanpa format, keluaran
  berupa teks. `stream-json` mengirim event satu objek per baris.

Scanner outbound memblokir beberapa pola token/private key umum secara fail-closed, tetapi heuristik
ini tidak menjamin semua secret terdeteksi. Audit log dan batas biaya belum tersedia.
