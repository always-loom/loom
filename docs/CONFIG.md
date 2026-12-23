# Lokasi config & data
- Global: ~/.nonius/config.toml, ~/.nonius/.env
- Tema TUI: ~/.nonius/theme.toml (`preset = "dark" | "light" | "catppuccin" | "gruvbox" | "tokyo-night"`)
- Keybindings TUI: ~/.nonius/keybindings.toml (`preset = "default" | "vim"`, override `action = "key"`)
- Proyek: ./nonius.toml, ./AGENTS.md
- Skills: ~/.nonius/skills/, ./.nonius/skills/
- Commands: ~/.nonius/commands/*.md
- Agents: ~/.nonius/agents/*.md
- Plugin: ~/.nonius/plugins/, ~/.nonius/nonius.lock, ~/.nonius/marketplaces/
- Plugin & lockfile: ~/.nonius/plugins/, ~/.nonius/nonius.lock
- Sesi: ~/.nonius/sessions.db
- Checkpoint: ~/.nonius/checkpoints/
- Memori lintas sesi: ~/.nonius/memory.sqlite3
- Audit tool: ~/.nonius/audit.jsonl
- Trust path TUI tersimpan di `$NONIUS_HOME/trusted-files/` untuk baca file dan `$NONIUS_HOME/trusted-workspaces/` untuk navigasi.

Catatan lintas OS: `~` berarti `HOME` (Linux/macOS) atau `USERPROFILE` (Windows, mis. `C:\Users\nama\.nonius`).
Direktori data dapat dipindah dengan env `NONIUS_HOME`. Alasan keputusan: `docs/DESIGN_DECISIONS.md` #14.

## Trust path TUI

Pilihan **Trust this path (don’t ask again)** menyimpan izin baca per file kanonis
dan workspace asal. Izin navigasi tersimpan per direktori tujuan. Kedua izin
berlaku saat Nonius dibuka kembali. [Panduan picker TUI](KEYBINDINGS.md#6-path-dari-paste-atau-drag-drop)

## Integrasi fase 4.6 dan 4.7

### LSP, Git, dan workspace

- `nonius lsp diagnostics src/lib.rs` dan `nonius lsp symbols src/lib.rs` menjalankan server bahasa
  lokal melalui stdio dan mencetak JSON. Instal `rust-analyzer`, `typescript-language-server`,
  atau `pyright-langserver` sesuai bahasa. Gunakan `--server`, `--language`, dan
  `--server-arg=--stdio` untuk memilih executable dan argumennya.
- Set `NONIUS_LSP_TOOLS=1` untuk mendaftarkan tool agent `lsp_diagnostics`. Akses dokumen
  dibatasi ke workspace dan eksekusi mengikuti izin serta sandbox sesi.
- `nonius git status` memeriksa worktree. `nonius git branch` menampilkan branch dan
  `nonius git branch <nama>` membuat serta beralih branch. Stage perubahan terlebih dulu
  sebelum `nonius git commit -m '<pesan>'`. Untuk branch yang telah di-push, jalankan
  `nonius git pr --head <branch> --title '<judul>' --body '<deskripsi>'` dengan `gh` yang sudah login.
- Aturan `.noniusignore` memakai sintaks gitignore. Perubahan file dan aturan ignore membuat
  pencarian berikutnya menyegarkan indeks.

### Keyring, OAuth, dan tracing

Aktifkan `api_key_keyring = true` pada entri `[providers.<id>]`. Kredensial yang ditemukan
melalui `api_key_env` mendapat prioritas. `nonius auth store <id>` membaca nilai melalui stdin,
misalnya dari password manager, dan `nonius auth remove <id>` menghapus entri lokal. Linux
memerlukan layanan Secret Service pada sesi desktop. macOS dan Windows memakai penyimpanan
kredensial bawaan OS.

Provider yang menerima token bearer dan mendukung OAuth device flow dapat memakai
`nonius auth login <id> --device-url <https-url> --token-url <https-url> --client-id <id>`
dengan opsi `--scope` sesuai provider. Setelah menyelesaikan verifikasi di browser, buka ulang
proses Nonius agar sesi menggunakan token baru. Jalankan login ulang saat token kedaluwarsa.
OAuth untuk server MCP tetap dikonfigurasi melalui `nonius mcp login`.
[RFC 8628](https://datatracker.ietf.org/doc/html/rfc8628)

Set `NONIUS_LOG=info` atau `NONIUS_LOG=nonius_core=debug` untuk tracing ke stderr. Event yang
cocok dengan pola secret atau kredensial aplikasi yang diketahui diganti penanda redaksi.

### Tes koneksi dan OAuth MCP

`nonius mcp test <server>` menguji handshake dan mengambil daftar tool dari satu server.
Perintah menampilkan transport atau metode autentikasi yang dipakai. Gunakan `--yes`
untuk menyetujui startup tanpa prompt interaktif.

Untuk client OAuth publik yang sudah terdaftar, isi client ID dan port loopback jika
server memerlukan redirect URI tetap.

```toml
[mcp.servers.example]
url = "https://example.com/mcp"
oauth_client_id = "nonius-client"
oauth_callback_port = 41237
```

Daftarkan redirect URI `http://127.0.0.1:41237/callback` pada server otorisasi untuk contoh ini.
Jalankan `nonius mcp login example`. Token client terdaftar disimpan di keyring OS. Jalankan
`nonius mcp logout example` untuk menghapusnya. Konfigurasi lama tetap memakai alur DCR.
[Registrasi client MCP](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization/client-registration#pre-registration)

### WebSocket dan ACP

Jalankan `nonius-server` di workspace dari konfigurasi provider yang aktif. Set
`NONIUS_SERVER_TOKEN` ke token acak kuat minimal 32 karakter ASCII tanpa spasi. Alamat default
`127.0.0.1:9375` bisa diganti dengan `NONIUS_SERVER_ADDR`, dengan alamat loopback. Akses jaringan
dapat diteruskan melalui reverse proxy TLS yang meneruskan header otorisasi.

- `GET /health` mengembalikan 204 ketika proses siap melayani.
- Hubungkan `GET /ws` dengan header `Authorization: Bearer <token>`. Setiap koneksi membuka
  satu sesi. Kirim JSON `{"type":"user_input","text":"tugas"}` untuk memulai giliran,
  `{"type":"interrupt"}` untuk membatalkan, atau `{"type":"shutdown"}` untuk menutup sesi.
  Jawab event `approval_requested` dengan
  `{"type":"approval_decision","call_id":"<id>","decision":"allow"}` atau `"deny"`.
  Tunggu `turn_finished` sebelum mengirim prompt berikutnya.

Untuk IDE yang mendukung ACP, konfigurasikan executable Nonius dengan argumen `acp` dan
direktori kerja workspace. `nonius acp` memakai stdin/stdout untuk ACP v1, sedangkan log memakai
stderr. Prompt teks, stream balasan, aktivitas tool, persetujuan sekali, dan pembatalan
dipetakan ke sesi Nonius. IDE yang mengiklankan kapabilitas form menerima pertanyaan
`ask_question` sebagai formulir. [ACP Elicitation](https://agentclientprotocol.com/protocol/v1/elicitation)
[ACP v1 Prompt Turn](https://agentclientprotocol.com/protocol/v1/prompt-turn)

### Gateway Telegram dan Discord

Jalankan `nonius-gateway telegram` atau `nonius-gateway discord` di workspace dengan
`NONIUS_GATEWAY_CHANNEL` dan `NONIUS_GATEWAY_USER` berisi ID numerik yang diizinkan. Set
`NONIUS_TELEGRAM_BOT_TOKEN` atau `NONIUS_DISCORD_BOT_TOKEN` sesuai pilihan. Telegram memakai
`getUpdates`, sehingga hapus webhook bot jika sebelumnya digunakan. Gunakan chat langsung
Telegram, atau atur bot agar menerima pesan biasa di grup terpilih. Discord mengambil
pesan via REST. Berikan akses melihat channel, riwayat pesan, dan mengirim pesan, serta
aktifkan akses Message Content bila diperlukan pada channel guild.

Kirim `!nonius <tugas>` dari pengguna terdaftar. Setiap pesan yang diterima membuka sesi
Plan tersendiri dan membalas di channel yang sama. Jika Nonius meminta pilihan,
balas dengan `/answer <id> <nomor>`, atau `/answer <id> cancel`. Saat opsi teks tersedia,
pakai `/answer <id> text <jawaban>`. Pertanyaan diproses dari pengguna dan channel yang sama.
Gunakan channel privat yang memang ditujukan untuk berbagi jawaban Nonius.
[Telegram Bot API](https://core.telegram.org/bots/api)
[Discord Message Resource](https://docs.discord.com/developers/resources/message)
