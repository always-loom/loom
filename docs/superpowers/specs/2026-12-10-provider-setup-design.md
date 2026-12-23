# Desain: Setup provider dengan deteksi model otomatis

Tanggal: 2026-12-10
Status: disetujui 10 Desember 2026

## Tujuan

Pengguna cukup memasukkan endpoint dan API key, lalu sistem mengambil daftar model
yang tersedia dan menyimpannya sebagai konfigurasi provider yang bisa langsung dipakai
agent. Deteksi model wajib bekerja untuk OpenAI, Anthropic, dan Gemini bawaan, serta
untuk endpoint kustom yang kompatibel OpenAI.

Dua pintu masuk, satu logika inti:

- **A. Di luar sesi** — `nonius setup` untuk instalasi baru dan `nonius provider add`
  untuk menambah/mengganti provider pada konfigurasi yang sudah ada.
- **B. Di dalam sesi** — perintah TUI `/provider` yang melakukan alur yang sama,
  menyimpan hasilnya, lalu mengganti model sesi yang sedang berjalan tanpa restart.

Jumlah provider dan model tidak dibatasi; entri baru ditambahkan ke config yang
sudah ada. Model lain dari provider tersimpan bisa ditambahkan lewat
`/model → Add model…` tanpa memasukkan endpoint atau key lagi.

## Non-goals

- Tidak ada penyimpanan API key di dalam `nonius.toml`; key tetap di OS keyring atau
  variabel environment.
- Tidak ada pengambilan daftar model lewat model/agent (tool call); ini alur pengguna.
- Tidak menambah transport server/ACP/gateway.
- Tidak menebak harga token model yang baru dideteksi; biaya tetap `None` sampai
  pengguna mengisinya.
- Tidak ada UI web; hanya CLI dan TUI.

## Anti-goals

- Flow yang memaksa pengguna mengetik model ID padahal endpoint menyediakan daftar model.
- Menulis ulang seluruh config sehingga komentar dan pengaturan pengguna hilang.
- Mendeteksi model dengan mengirim API key ke host selain endpoint yang diketik pengguna.

## Kondisi saat ini

- Provider dibangun dari `[providers.<id>]` (`base_url`, `api_key_env`,
  `api_key_keyring`, `prompt_cache`) dan `[models.<id>]` (`provider` dan metadata).
- `openai-compatible` sudah didukung dan wajib punya `base_url`; OpenAI bawaan
  menambahkan `/chat/completions`, Anthropic menormalkan ke `/v1/messages`, Gemini
  memakai endpoint kompatibel OpenAI Google, Ollama memakai `/v1` lokal.
- `nonius setup` menawarkan 4 provider tetap, meminta model ID manual, dan menolak
  berjalan bila config global sudah ada.
- Key disimpan lewat `nonius auth store <id>` (keyring) atau `api_key_env`.
- `available_models()` hanya membaca `[models]` dari config; tidak ada HTTP list model.
- Config global dan proyek digabung deep-merge; proyek menimpa global.

## Pendekatan yang dipertimbangkan

1. **Hanya A (setup sekali di awal).** Paling kecil, tapi tidak memenuhi kebutuhan
   mengganti provider saat sesi berjalan dan tetap butuh restart.
2. **Hanya B (di dalam sesi).** Nyaman untuk pengguna aktif, tapi tidak menyelesaikan
   onboarding instalasi baru karena TUI butuh config/provider yang valid untuk start.
3. **A + B dengan logika inti bersama (dipilih).** Logika deteksi, penyimpanan key,
   dan penulisan config berada di crate bersama; CLI dan TUI hanya berbeda di UI.
   Biaya: dua permukaan UI dan satu perubahan kecil pada `Core` agar bisa memuat
   ulang konfigurasi di tengah sesi.

## Keputusan desain

### Endpoint daftar model

Diverifikasi terhadap dokumentasi resmi (10 Desember 2026):

- **OpenAI**: `GET {base}/models` dengan `Authorization: Bearer <key>`, respons
  `{ "data": [{ "id": ... }] }`. `base` adalah `base_url` yang ada (default
  `https://api.openai.com/v1`).
- **Anthropic**: `GET {base}/v1/models` dengan `x-api-key` dan
  `anthropic-version: 2023-06-01` (nilai yang sudah dipakai adapter). Parameter
  `limit=1000` dan paginasi `has_more`/`last_id` bila diperlukan. Default API
  mengecualikan model `retired`.
- **Gemini**: `GET https://generativelanguage.googleapis.com/v1beta/models` dengan
  header `x-goog-api-key`, respons `{ "models": [{ "name": "models/<id>",
  "supportedGenerationMethods": [...] }] }`; hanya model yang mendukung
  `generateContent` yang ditampilkan, prefiks `models/` dibuang. Bila `base_url`
  Gemini di-override, endpoint dianggap kompatibel OpenAI dan memakai bentuk
  `{base}/models`.
- **Ollama**: `GET {base}/api/tags` (base default `http://localhost:11434`), nama
  model diambil dari `models[].name`.

Semua permintaan memakai timeout total 20 detik dan hanya dikirim ke endpoint yang
diketik/dipilih pengguna.

**Filter daftar model.** Gemini hanya menampilkan model dengan
`generateContent`. OpenAI dan endpoint kompatibel OpenAI menyembunyikan model
non-chat berdasarkan substring case-insensitive pada id: `embedding`, `tts`,
`whisper`, `transcribe`, `dall-e`, `moderation`, `image`, `audio`, `realtime`.
`--model <id>` melewati filter. Anthropic dan Ollama menampilkan semua yang
dikembalikan API.

### Protokol endpoint kustom

Preset menentukan protokol: OpenAI, Anthropic, Gemini, dan Ollama memakai adapter
masing-masing. Endpoint **Custom selalu kompatibel OpenAI**; tidak ada inferensi
protokol dari host dan tidak ada field flavor baru di config.

Alasannya: `ProviderConfig` tidak menyimpan jenis protokol dan
`ModelRouter::build_provider` memilih adapter hanya dari id provider. Menambah
field flavor berarti memperluas skema config dan router untuk kasus yang jarang
(proxy Anthropic/Ollama non-bawaan), sementara proxy kustom yang umum
(OpenRouter, LiteLLM, vLLM, gateway internal) berbicara OpenAI. Pengguna yang
butuh Anthropic, Gemini, atau Ollama memilih presetnya. Konsekuensinya endpoint
kustom yang hanya berbicara protokol Anthropic tidak didukung oleh alur ini dan
harus ditulis manual di config.

### Normalisasi base URL

Nilai yang disimpan adalah **root API yang diharapkan adapter chat**, sehingga
deteksi dan chat memakai aturan yang sama:

- **OpenAI/Custom**: buang akhiran `/chat/completions`; bila host persis
  `api.openai.com` dan path kosong, tambahkan `/v1`; selain itu pertahankan path
  yang diketik (mis. `https://openrouter.ai/api/v1`). Deteksi memakai `{root}/models`.
- **Anthropic**: root dinormalkan dari `…`, `…/v1`, atau `…/v1/messages` menjadi
  `…` (tanpa `/v1`), lalu deteksi memakai `{root}/v1/models`. Ini sejalan dengan
  `anthropic_endpoint` yang sudah ada.
- **Gemini**: preset tidak menulis `base_url` (memakai default adapter). Bila
  pengguna mengisi endpoint Gemini sendiri, endpoint itu diperlakukan sebagai
  kompatibel OpenAI seperti Custom.
- **Ollama**: root chat adalah `…/v1`; input `http://host:11434` menjadi
  `http://host:11434/v1`. Deteksi memakai root tanpa `/v1` lalu `/api/tags`.
  Preset dengan endpoint default tidak menulis `base_url`.

Fungsi `chat_root(flavor, input)` dan `models_url(flavor, chat_root)` menjadi satu
sumber aturan ini dan diuji terpisah.

### Penulisan konfigurasi

- Penulisan memakai `toml_edit` agar komentar dan urutan yang ada dipertahankan.
  File yang belum ada dibuat dengan `version = 1` dan `default_model`.
- Perubahan direncanakan dulu di memori sebagai satu langkah (`plan`), lalu
  ditulis atomik (file sementara + rename) setelah validasi lolos (`commit`).
- **Preflight memakai config gabungan efektif** (global + proyek + `.env` +
  environment), bukan hanya file tujuan. Sebelum menulis, `plan` menerapkan
  perubahan ke nilai global di memori, menggabungkannya dengan proyek, lalu
  memvalidasi hasilnya. Bila `NONIUS_MODEL`, `NONIUS_PROVIDER`, `active_profile`,
  atau config proyek membuat provider aktif tidak cocok dengan model baru,
  perintah gagal **sebelum** key disimpan dan sebelum file disentuh.
- Entri yang ditulis: `[providers.<id>]` (`base_url` bila bukan default,
  `api_key_keyring = true`), `[models."<model>"]` (`provider = "<id>"`), dan
  `default_model = "<model>"`.
- Model yang dipilih selalu menjadi `default_model`. Bila config proyek menimpa
  `default_model`, peringatan ditampilkan setelah preflight lolos.
- Metadata model tidak ditulis; default `ModelConfig` berlaku (context 128k,
  output 8k, tools aktif). Harga tetap kosong.
- Bila `[models.<model>]` sudah ada dengan provider berbeda di config gabungan,
  perintah gagal dengan pesan konflik dan meminta model lain; tidak menimpa
  diam-diam.
- Bila `[providers.<id>]` sudah ada dengan `base_url` berbeda di config gabungan,
  perintah gagal dan menyarankan `--id` lain. Bila sama, entri dipakai ulang;
  hanya field kredensial yang boleh berubah (lihat bagian API key).

### ID provider kustom

- Preset memakai id bawaan: `openai`, `anthropic`, `gemini`, `ollama`.
- Kustom: slug dari host, mis. `api.example.com` → `custom-api-example-com`.
- Endpoint yang sama pada host yang sama memakai id yang sudah ada (idempoten).
  Endpoint berbeda dengan slug yang sama **gagal** dan menyarankan `--id`; tidak
  ada sufiks otomatis.
- Keyring disimpan dengan id provider tersebut, konsisten dengan
  `nonius auth store <id>`.

### API key

- Key tidak pernah ditulis ke TOML. Default: simpan ke OS keyring lewat
  `credentials::store(id, key, None)` dan tulis `api_key_keyring = true`.
- Bila keyring gagal, perintah berhenti dengan pesan yang menyebutkan pilihan
  `api_key_env`; tidak ada fallback diam-diam.
- Bila entri provider lama punya `api_key_env` dan pengguna memasukkan key baru
  (mode keyring), `api_key_env` dihapus agar key yang baru tidak kalah oleh
  environment lama. Sebaliknya `--key-env <VAR>` menulis `api_key_env = "<VAR>"`
  dan menghapus `api_key_keyring`. Field `base_url` dan `prompt_cache` yang sudah
  ada tidak diubah saat entri dipakai ulang.
- CLI mendukung `--key-stdin` (key dibaca dari stdin) dan `--key-env <VAR>`
  (mencatat referensi environment tanpa menyimpan key). TUI selalu keyring.
- Input key di TUI ditampilkan tersamar.

### Alur A — CLI

`nonius setup` (instalasi baru) dan `nonius provider add` berbagi alur:

1. Pilih preset (OpenAI/Anthropic/Gemini/Ollama/Custom) — `nonius provider add`
   menerima `--provider <preset>`, wajib bila tidak ada TTY.
2. Untuk Custom: masukkan endpoint lewat `--endpoint <url>` atau prompt. Untuk
   preset: endpoint opsional (Enter = default).
3. Masukkan API key lewat prompt, `--key-stdin`, atau `--key-env <VAR>`.
4. Ambil daftar model; tampilkan bernomor (20 pertama + opsi ketik ID manual).
5. Pilih model (Enter = model pertama) — bisa dilewati dengan `--model <id>`.
6. Simpan key + config; cetak ringkasan dan peringatan bila proyek menimpa default.

Bila pengambilan daftar gagal, alur interaktif menampilkan error dan meminta model
ID manual. Mode non-interaktif tanpa `--model` berhenti dengan error.

Kompatibilitas: `nonius setup --model <id>` **tetap** berarti setup proyek Ollama
tanpa prompt seperti sekarang; perilaku itu tidak dipakai ulang untuk alur baru.
Opsi `--model` untuk melewati picker hanya ada di `nonius provider add`.
`nonius setup` interaktif tetap menulis `.env.example` seperti sekarang.

### Alur B — TUI `/provider`

Perintah TUI baru `provider` (muncul di picker `/`):

1. Dialog pilih preset.
2. Bila Custom: dialog input endpoint.
3. Dialog input API key (tersamar).
4. Notice "Mendeteksi model…" selama permintaan berjalan.
5. Dialog pilih model dari hasil deteksi. Bila hasil kosong atau deteksi gagal,
   dialog beralih ke input model ID manual dengan pesan error.
6. Simpan; lalu `Core` memuat ulang config dan sesi diganti ke model baru
   lewat `session_with_model`.

Esc membatalkan di langkah mana pun tanpa menyimpan apa pun. Error keyring,
konflik config, atau kegagalan deteksi ditampilkan sebagai notice dan dialog
kembali ke langkah yang relevan.

### Alur C — menambah model lain dari provider tersimpan (`/model`)

Picker `/model` mendapat entri khusus "Add model…" di akhir daftar:

1. Pilih provider yang sudah tersimpan (termasuk Custom).
2. Sistem mendeteksi ulang memakai `base_url` provider dan key yang tersimpan
   (keyring atau `api_key_env` yang tercatat); filter sama dengan alur penambahan.
3. Bila deteksi gagal atau kosong, dialog beralih ke input model ID manual.
4. Model yang dipilih ditambahkan sebagai `[models."<model>"]` dengan
   `provider = "<id>"`; provider, key, dan `default_model` tidak diubah.
5. `Core` memuat ulang config, lalu sesi diganti ke model tersebut.

Aturan konflik tetap: model yang sudah terdaftar untuk provider lain tidak
ditimpa; muncul error. Bila key tidak tersedia (keyring terkunci atau env var
tidak diset), alur berhenti dengan pesan dan tidak menulis apa pun. CLI tidak
mendapat subperintah baru untuk ini; `nonius provider add` dengan `--model` sudah
cukup untuk kasus non-interaktif.

### Perubahan `Core`

- `Core` mendapat `add_provider` (menambah provider + model pertama) dan
  `add_model_from_provider` (menambah model ke provider tersimpan). Keduanya
  memakai logika bersama, menulis config, lalu memuat ulang `Config` +
  `ModelRouter` di memori sehingga `available_models()` dan `session_with_model`
  langsung mengenal model baru.
- `Core` mengekspos daftar provider tersimpan (`configured_providers`) untuk
  dialog "Add model…".
- `run_loop`/`dispatch_action` TUI berubah dari `&Core` menjadi `&mut Core`.
- Deteksi model tidak memutasi `Core` dan bisa dipanggil dari CLI tanpa instance
  `Core`.

### Penempatan modul

- `crates/provider/src/discovery.rs`: flavor, penyusun request (URL + header),
  parser respons, pemanggilan HTTP, filter model.
- `crates/config/src/update.rs`: penulisan provider/model/default dengan
  `toml_edit`.
- `crates/core/src/provider_setup.rs`: preset, normalisasi endpoint, slug/dedupe
  id, orkestrasi discover → simpan key → preflight → tulis config, dengan
  penyimpan key yang bisa diinjeksi untuk pengujian.
- `frontends/cli/src/provider_cmd.rs`: subcommand `nonius provider add`.
- `frontends/cli/src/setup_cmd.rs`: memakai orkestrasi yang sama.
- `frontends/tui/src/provider_dialog.rs`: state machine dialog.
- `frontends/tui/src/app.rs`, `lib.rs`: render, aksi, dispatch async.

## Pengujian

- `nonius-provider`: normalisasi `chat_root`/`models_url` per flavor (termasuk
  `…/v1/messages`, `…/chat/completions`, Ollama tanpa `/v1`), URL+header per
  flavor, parser fixture OpenAI/Anthropic/Gemini/Ollama, filter
  `generateContent`, filter non-chat OpenAI, JSON rusak.
- `nonius-config`: update mempertahankan komentar, membuat file baru, idempoten,
  konflik model/provider, `default_model` diperbarui, preflight config gabungan.
- `nonius-core`: preset, slug/dedupe endpoint sama, konflik endpoint berbeda,
  `--id` eksplisit, orkestrasi dengan key store injeksi, config tanpa default,
  penolakan sebelum tulis saat environment memaku provider lain.
- `nonius-cli`: render ringkasan, parsing flag (`--endpoint`, `--key-env`,
  `--model`), fallback model manual, dan `setup --model` lama tetap proyek Ollama.
- `nonius-tui`: urutan dialog preset → endpoint → key → model, masking, Esc
  membatalkan, deteksi kosong/gagal beralih ke input model ID, error kembali ke
  langkah yang benar, entri "Add model…" memakai provider tersimpan dan
  menambahkan model tanpa menimpa default.
- `nonius-core`: `add_model_from_provider` memakai key/env tersimpan, menolak
  model yang sudah dimiliki provider lain, dan tidak mengubah provider/default.
- Manual: `nonius provider add` terhadap OpenAI/Anthropic/Gemini (key asli tidak
  tersedia di CI) dan `/provider` di TUI dengan endpoint mock lokal.

## Dokumentasi

`docs/CONFIGURATION.md` (alur baru dan tabel endpoint), `docs/FEATURES.md`,
`docs/KEYBINDINGS.md` (`/provider`), `docs/DESIGN_DECISIONS.md` (keputusan baru),
`docs/ARCHITECTURE.md` (kontrak deteksi + reload), `docs/STATUS.md`,
`docs/ROADMAP.md`, dan `frontends/cli/templates/setup-options.toml`.
