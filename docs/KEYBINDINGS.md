# Input TUI: paste, copy, dan keybinding (lintas OS)

Status: implementasi lokal tersedia; **CI native tiga OS dan checklist manual §10 belum dijalankan**.
Yang bertanda **[verifikasi manual]** berasal dari pengetahuan umum dan harus dicoba langsung di terminalnya.
Implementasi menggunakan `nonius-clipboard` untuk normalisasi, seleksi, resolusi path, clipboard native/OSC 52,
dan normalisasi gambar. Semua ekstensi file yang lolos kebijakan workspace menjadi mention `@path`; ekstensi
tak dikenal tetap diteruskan sebagai referensi file untuk diperiksa agent. TUI mengaktifkan bracketed paste di Linux/macOS, mouse capture, serta burst detection
di Windows/fallback. Clipboard file list hanya menjadi mention bila seluruh path adalah file di dalam workspace.

Konfigurasi opsional:

```toml
[tui]
paste_burst = "auto" # auto | off
osc52 = "auto"       # auto | always | never
copy_on_select = true
```

## 1. Masalah yang harus diselesaikan

1. Terminal sering menangkap tombol paste/copy sendiri (Cmd+V, Cmd+C, Ctrl+Shift+V/C, kadang Ctrl+V/Ctrl+C),
   sehingga aplikasi tidak pernah melihatnya.
2. Paste dari terminal hanya membawa **teks**. Gambar tidak bisa lewat jalur itu.
3. Di Windows, crossterm tidak mengirim `Event::Paste` (lihat fakta di bawah).
4. Clipboard sistem tidak selalu bisa diakses (SSH, container, tanpa display).
5. Saat mouse capture aktif, seleksi native terminal mati.

Karena itu **tidak ada satu jalur tunggal**: tiap aksi punya jalur utama + fallback, terdeteksi saat startup,
dan dilaporkan oleh `/doctor`.

## 2. Fakta yang sudah diperiksa (5 Des 2026; periksa ulang versi terbaru sebelum implementasi)

- **crossterm di Windows tidak menghasilkan `Event::Paste`.** Event source Windows hanya membaca key event; paste datang
  sebagai rentetan `Event::Key(Char)` (issue crossterm #737). Di API konsol legacy, `EnableBracketedPaste` mengembalikan
  error "Unsupported". Mengaktifkan bracketed paste di Windows tanpa parser membuat `ESC[200~ ... ESC[201~` muncul sebagai
  key event rusak, jadi **jangan aktifkan di Windows** kecuali changelog crossterm terbaru membuktikan sudah didukung.
- crossterm punya fitur `osc52` (modul `crossterm::clipboard`) dan deteksi protokol keyboard kitty
  (`supports_keyboard_enhancement`, tersedia di Unix dan Windows). Periksa API-nya sebelum dipakai.
- **OSC 52 tidak seragam.** Terminal berbasis VTE (GNOME Terminal, XFCE Terminal) tidak mendukungnya dan sebagian versi
  malah mencetak sekuensnya. iTerm2 butuh izin eksplisit ("Applications in terminal may access clipboard"). tmux butuh
  `set-clipboard on|external`. Sumber berbeda-beda soal Terminal.app (ada yang bilang diabaikan, ada yang bilang
  didukung sejak Ventura): **anggap tidak andal**. kitty, WezTerm, Alacritty, foot, ghostty, dan Windows Terminal
  umumnya mendukung.
- iTerm2: Option+drag tetap memberi seleksi native walau mouse reporting aktif. Windows Terminal punya binding default
  untuk Ctrl+C (menyalin bila ada seleksi native), sumber komunitas.
- **[verifikasi manual]** Cmd+V/Cmd+C di macOS selalu ditangani terminal; Ctrl+V di Windows Terminal umumnya ditangani
  terminal (paste); Shift+drag melewati mouse reporting di banyak terminal Linux/Windows; Terminal.app butuh opsi
  "Use Option as Meta key" agar Alt/Option sampai ke aplikasi.

## 3. Arsitektur input

```
crossterm Event --> InputNormalizer (logika murni, menerima waktu yang disuntikkan)
                --> InputAction { Paste(String), PasteFromClipboard, PasteImage, Copy, Interrupt, Key, Mouse, ... }
                --> App::update()
```

- Semua logika (burst, seleksi, resolusi path, rantai fallback clipboard) ada di crate dan **diuji di Linux tanpa TTY**
  dengan waktu/env/backend palsu. Loop terminal hanya menyalurkan event.
- Hanya proses `KeyEventKind::Press` dan `Repeat`; abaikan `Release` (Windows mengirimnya juga).
- Sanitasi semua teks paste: `\r\n` dan `\r` jadi `\n`; buang karakter kontrol selain `\n` dan `\t`
  (mencegah injeksi escape sequence ke terminal saat dirender).

## 4. Paste: tiga jalur

**A. Bracketed paste** (`Event::Paste`): Linux dan macOS saja. Menangani Cmd+V, Ctrl+Shift+V, klik tengah, dan paste lewat SSH.

**B. Deteksi paste-burst** (fallback; utama di Windows): kumpulkan karakter yang datang beruntun sebagai satu paste.
- Karakter dianggap burst bila jeda antar event < `paste_burst_ms` (mulai 10 ms; **ukur di lapangan**) dan ada
  ≥ `paste_burst_min_chars` (mulai 3). Hanya karakter cetak, `Enter`, `Tab` tanpa modifier selain Shift.
- `Enter` di dalam burst = newline literal, **bukan submit**. Burst berakhir saat jeda > 2x ambang atau ada tombol non-karakter.
- Burst yang hanya 1-2 karakter dikembalikan sebagai ketikan biasa. Karakter pertama boleh ditahan sebentar (≤ ambang) agar bisa diklasifikasi.
- Config `tui.paste_burst = auto|off` (auto: aktif di Windows dan bila bracketed paste tidak aktif). Risiko: ketikan sangat cepat atau key repeat; mitigasi lewat ambang dan tes.

**C. `Ctrl+V` sebagai key event**: aplikasi membaca clipboard sistem sendiri (arboard). Urutan: daftar file (bila backend mendukung) → gambar → teks.
Gagal (SSH/headless) → toast jelas: "Clipboard tidak tersedia. Pakai paste terminal (Cmd/Ctrl+Shift+V) atau `@path`."

| Lingkungan | Yang sampai ke aplikasi | Jalur |
|---|---|---|
| macOS (Terminal.app, iTerm2, Ghostty, kitty, WezTerm) | Cmd+V diambil terminal → teks | A. Ctrl+V sampai ke app → C |
| Linux (GNOME/XFCE Terminal, Konsole, kitty, Alacritty, foot) | Ctrl+Shift+V diambil terminal → teks | A. Ctrl+V sampai ke app → C (butuh X11/Wayland) |
| Windows Terminal | paste terminal → rentetan key event | B. Ctrl+V bila sampai ke app → C **[verifikasi manual]** |
| Windows konsol legacy | rentetan key event | B. Ctrl+V → C **[verifikasi manual]** |
| SSH (apa pun) | hanya teks dari terminal lokal | A/B saja. Gambar: `@path` file di mesin remote |
| tmux/screen | bergantung multiplexer | A bila diteruskan **[verifikasi manual]** |

Paste panjang (> 20 baris atau > 2000 karakter) ditampilkan `[Pasted ~N lines]`; isi asli disimpan terpisah dan
diperluas saat dikirim. Menghapus placeholder = menghapus paste.

## 5. Gambar

- Jalur: `Ctrl+V` bila clipboard berisi gambar, `Alt+V`, dan perintah `/paste-image` (**jalur paling andal lintas terminal**).
`@path` selalu bisa dipakai. Di macOS Terminal.app `Alt+V` bisa tidak sampai **[verifikasi manual]**, jadi `/paste-image` yang utama di sana.
- Pipeline: clipboard RGBA → PNG (crate `image`) → batasi/resize (`attachments::image_resize`, `limits`) → penanda `[Image #N]` di editor.
- Linux: arboard butuh dukungan Wayland yang diaktifkan lewat feature bila sesi Wayland (periksa dokumentasi arboard);
  headless/SSH tidak punya clipboard → pesan jelas, arahkan ke `@path`. macOS dan Windows: native.
- Model tanpa dukungan gambar (`provider::capabilities`) → peringatan + tawarkan abaikan/OCR.

## 6. Path dari paste atau drag-drop

Drag file ke terminal umumnya menempelkan path sebagai **teks**, jadi masuk jalur A/B. Paste clipboard native
memasukkan daftar file sebagai mention `@path` untuk semua ekstensi, termasuk ekstensi kustom; path ber-spasi
dibungkus tanda kutip. Daftar clipboard boleh berisi file dari workspace lain. Saat prompt dikirim,
Nonius meminta izin sebelum membaca file eksternal, termasuk mention absolut `@path`. Penolakan melewati
file itu saja. Teks prompt dan lampiran lain tetap diproses. Jika keduanya kosong, Nonius tidak memanggil model.
Batas lampiran 10 MiB per file tetap berlaku. Fungsi murni
`platform::paths::resolve_dropped(input, style) -> Vec<PathBuf>` menangani kutip tunggal dan
ganda, spasi yang ditulis sebagai `\ `, beberapa path, serta URI `file://` dengan percent-decoding.
Format Windows mencakup path drive dan UNC. Nonius mencari path relatif dari workspace aktif.
Path di editor harus valid UTF-8.
Paste teks atau drag-drop mengubah path file yang dikenali menjadi `@path`, termasuk
file di luar workspace. Nonius juga mengenali path absolut di awal prompt dan
mempertahankan pertanyaan setelahnya. Gunakan kutip jika path sebelum pertanyaan
mengandung spasi.
Untuk mention manual, gunakan kutip ganda atau tunggal jika nama file mengandung spasi atau tanda baca.
Contoh `@"docs/notes [1].md"`. Di dalam kutip ganda, tulis `\"` untuk tanda kutip ganda dalam nama file.

Buka pengelola draf lewat `/attachments` atau `Alt+A`. Pilih file atau gambar dengan `↑`/`↓`.
Tekan `Delete` atau `Backspace` untuk menghapus item. Tekan `Enter` atau `Esc` untuk kembali ke editor.
`/attachments` dikirim sebagai perintah tersendiri. Gunakan `Alt+A` saat draf sudah berisi teks.
Tool baca juga meminta izin untuk file eksternal. Dialog memberi pilihan **Allow once**,
**Trust this path (don’t ask again)**, dan **Deny**. Gunakan `y`, `s`, `n`, atau pilih dengan
`↑`/`↓` dan `Enter`. **Deny** adalah pilihan awal, dan `Esc` juga menolak.
Trust baca berlaku untuk satu file kanonis dari workspace asal yang sama.

Tanpa argumen, `/cd` dan `/dir` membuka picker di root workspace aktif.
`/workspace` membuka picker di induk workspace aktif dan dapat menjelajah ke atas.
Tekan `→` untuk membuka subdirektori, `←` untuk naik, atau ketik untuk memfilter daftar.
Tekan `Enter` pada subdirektori atau baris **Use this directory** untuk memilih tujuan.
Picker hanya menampilkan metadata direktori selama menjelajah. Pemilihan tujuan memakai dialog izin.
Path yang ditulis langsung juga meminta verifikasi jika tujuan belum dipercaya.
Trust navigasi berlaku untuk direktori tujuan. [Lokasi penyimpanan trust](CONFIG.md#trust-path-tui)

## 7. Copy

- **Seleksi digambar TUI sendiri** (mouse capture aktif). Bypass seleksi native: Shift+drag (banyak terminal) / Option+drag
  (iTerm2); tampilkan di `/help`. Cmd+C / Ctrl+Shift+C hanya menyalin seleksi native terminal, bukan seleksi TUI.
- Model seleksi: sel layar → rentang teks sumber (hormati wrap dan lebar karakter lebar/emoji; jangan ikut menyalin border/gutter);
  klik 2x = kata, 3x = baris; drag ke tepi = scroll otomatis.
- `Ctrl+C`: ada seleksi → salin dan hapus seleksi; tanpa seleksi → interupsi (`Op::Interrupt`); tekan 2x berturut → keluar.
- Seleksi mouse otomatis menyalin teks (`tui.copy_on_select`, default true); set false untuk menonaktifkan.
- `/copy` menyalin balasan terakhir (jalur andal tanpa seleksi).
- **Backend, berurutan:**
  1. Native (arboard) bila sesi lokal dan clipboard tersedia.
  2. OSC 52 bila SSH/headless/tmux **dan** terminal ada di allowlist (deteksi `WT_SESSION`, `TERM_PROGRAM` ∈ {iTerm.app, WezTerm, ghostty, vscode},
     `TERM` kitty/alacritty/foot) atau `tui.osc52 = "always"`. **Jangan kirim ke terminal tak dikenal atau VTE.** Di tmux butuh
     `set-clipboard` + pembungkus passthrough. Batasi ukuran payload dan beri tahu bila dipotong.
  3. Gagal semua → toast jelas + tawarkan simpan ke file.
- Selalu tampilkan hasil ("Tersalin via native/osc52"). Di Linux X11 proses pemilik clipboard harus tetap hidup (TUI jangka panjang aman; `exec` tidak menyalin).

## 8. Keybinding TUI

| Aksi | Tombol | Catatan |
|---|---|---|
| Kirim prompt | `Enter` | dapat diubah melalui `tui.submit_key` |
| Tambah baris | `Shift+Enter` atau `Alt+Enter` | berlaku jika `tui.submit_key = "enter"` |
| Command palette | `Ctrl+K` atau `Ctrl+P` | buka palette untuk aksi cepat dan navigasi perintah |
| Cari percakapan | `Ctrl+F` | buka pencarian di riwayat chat; `Enter`/`Shift+Enter` berikutnya/sebelumnya, `Esc` tutup |
| Interupsi / salin | `Ctrl+C` | salin bila ada seleksi; 2x untuk keluar |
| Paste | `Ctrl+V` + paste bawaan terminal | lihat §4 |
| Paste gambar | `Alt+V`, `/paste-image` | |
| Kelola lampiran | `Alt+A`, `/attachments` | `↑`/`↓` pilih, `Delete`/`Backspace` hapus, `Enter`/`Esc` tutup |
| Batal seleksi / tutup dialog | `Esc` | |
| Salin balasan terakhir | `/copy` | |
| Pilih kata / baris | klik 2x / 3x | |
| Klik link di chat | klik mouse | membuka atau menyalin URL, path file, dan perintah yang dapat diklik |
| Approval tool | `y` / `s` / `n` | izinkan / izinkan sesi ini / tolak |
| Review diff per hunk | `h`, `↑`/`↓`, `Space`, `Enter`, `Esc` | pilih hunk perubahan file. `PageUp`/`PageDown` menggulir. `Esc` kembali ke dialog izin |
| Izin file eksternal atau navigasi | `y` / `s` / `n` | izinkan sekali / percayai path / tolak |
| Mode agent runtime | `/mode [build\|plan\|plan-only]` | ganti mode eksekusi sesi aktif saat runtime lewat `CoreSession::set_mode` |
| Tema TUI | `/theme [nama]` | ganti preset tema (`dark`, `light`, `catppuccin`, `gruvbox`, `tokyo-night`) |
| Daftar worktree | `/worktrees` | buka modal manajemen git worktree |
| Mode keputusan | `/permissions`, `↑`/`↓`, `Enter`, `Esc` | pilih kapan agent menunggu keputusan pengguna |
| Picker model | `/model` atau `/models`, ketik ID/provider untuk filter, `↑`/`↓`, `Enter`, `Esc` | model dikelompokkan menurut provider; `Add model…` membuka provider tersimpan, `Add provider…` membuka setup provider |
| Direktori | `/cd <path>` atau `/dir <path>` | pilih subdirektori workspace aktif, lalu verifikasi tujuan |
| Workspace | `/workspace <path>` | verifikasi tujuan, lalu mulai sesi dengan model aktif |
| Picker direktori | `/cd`, `/dir`, `/workspace` | `←` naik, `→` buka, ketik untuk filter, `Enter` verifikasi tujuan |
| Kelola provider | `/provider`, ketik untuk filter provider, `↑`/`↓`, `Enter`, `Esc`/`Ctrl+C` | pilih provider untuk melihat model hasil discovery atau `Add provider…` untuk menambah provider |
| Pilih model provider | `Space`, `Enter` | `Space` memilih beberapa model; `Enter` tanpa pilihan menyimpan semua model hasil discovery. Untuk provider custom: pilih preset, isi nama, endpoint, API key, lalu model |
| Meter konteks | statusbar, `/context` | estimasi riwayat, draf, skill, dan lampiran sebelum kirim |
| Pencarian simbol | `/symbols <identifier> [root repo ...]` | tampilkan lokasi deklarasi dan kemunculan identifier |
| Ringkas riwayat | `/compact` | meringkas pesan lama secara manual dan menyimpan ke SQLite |
| Pemakaian & biaya | `/usage`, `/cost` | menampilkan turn, token, cache, estimasi USD, dan rincian per model |
| Picker sesi / resume | `/resume`, ketik untuk filter, `↑`/`↓`, `Enter`, `Esc` | memuat riwayat tersimpan (auto-judul dari pesan pertama) |
| Fork sesi | `/fork`, `↑`/`↓`, `Enter` | salin percakapan sampai pesan yang dipilih ke sesi baru |
| Impor sesi | `/import <path.json>` | buka ekspor Nonius sebagai sesi baru di workspace aktif |
| Ekspor sesi | `/export` | menulis JSON sesi aktif ke `nonius-export-<id>.json` di workspace |
| Diff workspace | `/diff` | menampilkan `git status` dan `git diff` workspace |
| Picker `/` | `/` di awal baris atau setelah spasi, `↑`/`↓`, `Enter`, `Esc` | command, tool, MCP, dan skill; `Enter` menyisipkan `/nama ` |
| Picker `@` | `@` di awal baris atau setelah spasi, `↑`/`↓`, `Enter`, `Esc` | file workspace dan skill; skill disisipkan sebagai `@skill:nama ` |
| Skill lewat `/` | `/nama-skill args` | body skill menjadi prompt; `args` ditambahkan di akhir |
| Skill lewat `@` | `@skill:nama` | body skill diekspansi sebelum mention file diproses |

Tombol `h` tampil saat diff punya beberapa hunk. Semua hunk mula-mula terpilih.
Kosongkan pilihan pada hunk yang ingin dilewati. `Enter` menerapkan pilihan untuk operasi itu.
Jika file berubah selama review, Nonius meminta tool menyiapkan perubahan lagi.

`/fork` menawarkan pesan percakapan yang tersimpan. Pertukaran panggilan tool tetap utuh di riwayat salinan.
`/import "session copy.json"` menerima JSON dari `/export` hingga 32 MiB. Impor memakai model bawaan
jika model lama belum terkonfigurasi. Sesi baru mulai dengan pencatatan pemakaian dan izin baru.

Picker model menerima filter gabungan seperti `sonnet :image :tools :ctx>=65536`.
Filter `:pdf` memeriksa dukungan PDF inline. Filter `:ctx>=N` memakai ukuran jendela sebelum cadangan output.

Meter memakai kapasitas setelah cadangan output. Estimasi file lokal memakai ukuran atau jenis file.
File eksternal menunggu izin. System prompt dan skema tool dapat memakai konteks tambahan.

`/symbols handle "../repo dengan spasi"` mencari identifier secara leksikal.
Nonius memindai workspace aktif dan root Git tambahan yang disebut, mengikuti aturan ignore.
Hasil dapat memuat nama yang sama dari scope berbeda. Pencarian dibatasi hingga delapan root,
20.000 file sumber, 512 KiB per file, dan 500 kecocokan.

Ubah pintasan kirim prompt melalui konfigurasi global atau proyek.

```toml
[tui]
submit_key = "alt+enter"
```

Pilihan yang tersedia adalah `enter` (bawaan), `ctrl+enter`, `alt+enter`, dan
`ctrl+shift+enter`. Jika pintasan kirim memakai modifier, `Enter` menambah baris.
Picker memakai `Enter` untuk memilih.

TUI mengaktifkan pelaporan modifier Kitty jika terminal mendukungnya.
Jika terminal mengirim `Shift+Enter` sebagai `Enter` biasa, gunakan `Alt+Enter`
untuk menambah baris pada pengaturan bawaan.

### Footer dinamis

Baris hint di footer berubah sesuai status TUI:
- **Idle**: pintasan kirim, palette (`Ctrl+K`/`Ctrl+P`), cari (`Ctrl+F`), dan perintah umum.
- **Running**: pintasan interupsi (`Ctrl+C`) selama agent atau tool berjalan.
- **Approval**: opsi `y` (izinkan), `s` (izinkan sesi ini), `n` (tolak), dan `h` bila diff memiliki beberapa hunk.
- **Trust modal**: opsi `y` (izinkan sekali), `s` (percayai path), `n`/`Esc` (tolak).

### Mode keputusan sesi

- **Ask for decisions** adalah mode bawaan. Agent memakai `ask_question` untuk keputusan penting dan menampilkan approval sesuai kebijakan sesi.
- **Continue without questions** membiarkan agent memilih sendiri sambil tetap meminta approval yang diwajibkan.
- **Auto-approve workspace edits** juga mengizinkan setiap edit workspace yang sudah lolos pemeriksaan kebijakan. Approval lain tetap mengikuti aturan sesi, termasuk shell, file eksternal, navigasi workspace, startup MCP, dan persetujuan rencana.

Pergantian model mempertahankan pilihan dalam sesi aktif. Sesi baru atau yang dimuat
ulang mulai dengan **Ask for decisions**.

## 9. `/doctor` harus melaporkan

OS dan arsitektur; terminal terdeteksi (`WT_SESSION`, `TERM_PROGRAM`, `TERM`); sedang SSH/tmux; bracketed paste aktif atau tidak;
mode paste-burst; protokol keyboard enhanced didukung; backend clipboard yang tersedia (native/OSC 52) dan alasannya bila tidak;
level sandbox yang benar-benar aktif.

## 10. Pengujian

**Otomatis (Linux, tanpa TTY):** `InputNormalizer` dengan waktu palsu (burst, Enter di tengah paste, ketikan cepat bukan paste);
`resolve_dropped` per `PathStyle` termasuk gaya Windows dan UNC; model seleksi (kata/baris, wrap, karakter lebar);
rantai fallback clipboard dengan backend palsu; sanitasi paste; keputusan allowlist OSC 52 dari env palsu.

**Manual (manusia, WAJIB sebelum rilis; agent tidak boleh mengklaim lulus):** ulangi di macOS (Terminal.app, iTerm2),
Windows (Windows Terminal, konsol legacy), Linux (GNOME/XFCE Terminal), SSH, dan tmux:
- [ ] paste teks multi-baris tidak men-submit; paste 1000 baris jadi placeholder
- [ ] `Shift+Enter` menambah baris, `Enter` mengirim, dan `Alt+Enter` menambah baris pada pengaturan bawaan
- [ ] `Ctrl+V` teks; `Ctrl+V` gambar; `Alt+V`; `/paste-image`
- [ ] drag file ke terminal menjadi `@path` (dengan spasi di nama file)
- [ ] mention manual dan paste mempertahankan tanda baca serta kutip dalam nama file yang didukung OS
- [ ] `Alt+A` menghapus satu file atau gambar dari draf dan mempertahankan item lain
- [ ] seleksi mouse + `Ctrl+C` menyalin; tanpa seleksi menginterupsi; 2x keluar
- [ ] `/copy`; OSC 52 lewat SSH ke terminal lokal; perilaku di tmux
- [ ] `/doctor` melaporkan kapabilitas dengan benar
- [ ] approval file menampilkan diff yang sesuai; `y`/`s`/`n` bekerja
- [ ] file eksternal dari clipboard, mention absolut, dan tool baca meminta izin sebelum dibaca
- [ ] menolak satu lampiran eksternal tetap melanjutkan prompt dan lampiran lain
- [ ] `/cd`, `/dir`, dan `/workspace` bisa menjelajah folder dan meminta izin untuk tujuan yang dipilih atau diketik
- [ ] opsi **Allow once** meminta izin lagi, **Deny** membatalkan aksi, dan **Trust this path** berlaku setelah Nonius dibuka kembali
- [ ] `/model` mengganti model sesi aktif; `/resume` memuat riwayat dan model tercatat
- [ ] `/mode`, `/theme`, dan `/export` tanpa argumen membuka `ChoicePickerState` modal; argumen langsung tetap jalan sebagai shortcut
- [ ] `~/.nonius/keybindings.toml` memuat preset `default` atau `vim` dan memberi peringatan non-fatal bila ada konflik key combo
