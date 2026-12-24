# Dukungan lintas platform: Linux, macOS, Windows

Target: Linux (x86_64, aarch64), macOS (Apple Silicon dan Intel), Windows 10/11 (x86_64; Windows Terminal dianjurkan).
Pengembangan dan tes lokal pemilik proyek dilakukan di **Linux**, jadi dukungan macOS/Windows dijamin lewat 4 lapis di bawah.
**Jangan pernah mengklaim "teruji di macOS/Windows" bila yang dijalankan hanya Linux.**

## 1. Cara menjamin macOS dan Windows dari mesin Linux

1. **Logika murni yang diuji di Linux.** Kode yang berbeda per OS ditulis sebagai fungsi murni dengan OS/env/waktu sebagai
   *parameter* (`Os`, `PathStyle`, `ShellKind`, peta env, jam palsu), bukan `cfg!`/`std::env` di dalam logika. Contoh: quoting
   PowerShell, resolusi path `C:\...` dan UNC, penentuan `NONIUS_HOME`, deteksi terminal dari env. Semuanya ada di crate
   `platform` dan diuji di Linux untuk ketiga gaya.
2. **Cek kompilasi lintas target dari Linux:** `just platforms` (`scripts/check_platforms.sh`) menjalankan `cargo check`
   untuk Linux x86_64/aarch64, macOS x86_64/aarch64, dan Windows MSVC x86_64/aarch64. Menangkap kesalahan `cfg` dan API OS.
   Crate yang membawa dependensi C (mis. rusqlite "bundled") dikecualikan karena butuh compiler C asing; CI native mencakupnya.
   Perbarui daftar `EXCLUDE` di skrip saat menambah crate dengan dependensi C (mis. `git2`).
3. **CircleCI native** menjalankan format, Clippy dengan `-D warnings`, dan tes workspace. Job
   `workspace` berjalan di Linux dan memakai suite `rust workspace` untuk menyimpan laporan JUnit.
   Job `workspace-macos` berjalan di Apple Silicon dan job `workspace-windows` memakai Rust MSVC x86_64
   via Rustup. Kedua job menjalankan `cargo test --workspace --locked`. Konfigurasi ada di
   [konfigurasi CircleCI](../.circleci/config.yml) dan [definisi suite](../.circleci/test-suites.yml).
   [Workflow yang lulus pada a7d415e](https://app.circleci.com/workflow/c5288faf-d708-42e3-a786-2bd2865eacc2)
4. **Uji manual** (daftar di `docs/KEYBINDINGS.md` §10 dan bagian 4 di bawah) dijalankan manusia di mesin macOS/Windows.

## 2. Aturan kode

- `cfg(windows)` / `cfg(unix)` / `cfg(target_os = "macos")` hanya di crate `platform` dan di modul implementasi di balik
  trait (`Sandbox`, `Clipboard`, `ProcessKiller`, `ShellLauncher`). Frontend dan logika bisnis tidak memakai `cfg` OS
  (pengecualian: pemasangan terminal di `tui`).
- Selalu sediakan implementasi untuk **ketiga** OS atau fallback eksplisit yang mengembalikan error/peringatan jelas.
  Jangan `#[cfg(unix)]` tanpa pasangan `#[cfg(not(unix))]`.
- Tes yang bergantung OS diberi `#[cfg(unix)]`/`#[cfg(windows)]`; tes logika murni berjalan di semua OS.
- Pakai `Path`/`PathBuf`, bukan penggabungan string. Jangan menaruh path absolut atau pemisah (`/`, `\`) di kode.
- `unsafe` dilarang (lint workspace `forbid`). Untuk process group/Job Object/API OS, utamakan crate pembungkus aman.
  Bila mustahil, isolasikan di satu crate kecil tanpa lint workspace dan catat di `DESIGN_DECISIONS.md`.

## 3. Keputusan per area

| Area | Keputusan |
|---|---|
| Direktori data/config | `~/.nonius` di semua OS (di Windows `%USERPROFILE%\.nonius`), override `NONIUS_HOME`. Home dari `HOME` (Unix) / `USERPROFILE` (Windows). |
| Path & workspace | Cek "di dalam workspace" dengan canonicalize + prefix; bandingkan **tanpa membedakan huruf besar/kecil** di Windows dan macOS (sistem file default-nya begitu), membedakan di Linux. Waspadai symlink/junction. Tampilkan path tanpa awalan `\\?\`. |
| Akhir baris | `read` mempertahankan apa adanya; `edit`/`apply_patch` mendeteksi LF vs CRLF per file dan **mempertahankannya**. Buang BOM saat membaca, jangan menambah BOM. Repo memakai `.gitattributes` `eol=lf`. |
| Tulis file | Atomik: tulis ke file sementara di direktori yang sama lalu rename. Windows: coba ulang bila file terkunci. Tolak nama file terlarang Windows (`CON`, `NUL`, `COM1`, ...) dan karakter terlarang saat model menulis file. Perhatikan batas panjang path Windows. |
| Tool `shell` | Unix: `$SHELL` (fallback `/bin/sh`) dengan `-c`. Windows: `pwsh` → `powershell.exe` → `cmd.exe`, dengan `-NoProfile -NonInteractive -Command`. Semua shell melewati execpolicy dan permission manager. Linux menjalankan shell dari thread launcher Landlock: ABI 1–3 ditolak secara default (tanpa aturan jaringan) kecuali opt-in `NONIUS_ALLOW_LANDLOCK_NO_NETWORK=1`; ABI 4–9 menegakkan aturan TCP saja (`BindTcp`/`ConnectTcp`, UDP tidak dibatasi); ABI 10+ menegakkan TCP+UDP. macOS memakai profil Seatbelt melalui `sandbox-exec` (deprecated); kegagalan launcher tidak diturunkan diam-diam. Windows memakai AppContainer dan Job Object untuk kebijakan terbatas. Approval tetap wajib untuk setiap shell. Kebijakan `full` dengan sengaja menonaktifkan sandbox. OS/shell/backend disediakan sebagai runtime context. |
| Batal / proses anak | `command-group` menggunakan process group di Unix dan Job Object di Windows untuk membersihkan proses turunan. Runner hook Windows menunggu exit code dari proses shell. Uji pembatalan dari terminal ada di checklist manual. |
| Menjalankan executable luar (`npx`, `git`, `node`) | `nonius-platform::exec::resolve_executable` mencari command relatif tanpa pemisah di `PATH` dan, di Windows, melalui `PATHEXT` tanpa membedakan huruf besar/kecil (mis. `npx.cmd`). Command relatif dengan pemisah diselesaikan terhadap akar workspace; absolut dipakai apa adanya. Resolver diuji di Linux dengan `Os`/`PATH`/`PATHEXT` eksplisit. Perhatikan escaping argumen ke `.cmd`/`.bat` (baca catatan keamanan `std::process::Command` terbaru). Berlaku untuk MCP stdio, hook, dan installer. |
| Sandbox | Linux: Landlock diterapkan pada thread launcher dan proses turunannya — ABI 1–3 ditolak secara default (opt-in `NONIUS_ALLOW_LANDLOCK_NO_NETWORK=1`), ABI 4–9 menegakkan filesystem + TCP saja (UDP tidak dibatasi), ABI 10+ menegakkan filesystem + TCP/UDP. macOS: profil Seatbelt melalui `sandbox-exec` yang deprecated; fail-closed jika launcher gagal. Windows: AppContainer dengan ACL pada salinan privat workspace, Job Object, dan tanpa kapabilitas jaringan. `read-only` memberi akses baca workspace, sementara `workspace-write` juga memberi akses tulis. Launcher berhenti jika AppContainer tidak tersedia. `nonius doctor` menampilkan hasil probe. |
| Server MCP (stdio) | Dijalankan sebagai subprocess lewat stdin/stdout di bawah sandbox yang sama dengan tool shell; `read-only`/`workspace-write` membatasi filesystem dan (Linux/Windows) jaringan, `full` menonaktifkan sandbox. Batal/timeout membunuh seluruh pohon proses. Start dibatasi 30 detik dan stderr disimpan maksimal 8 KiB. Pada Windows, kebijakan terbatas memerlukan executable native seperti `node.exe` dengan argumen skrip JavaScript. Instalasi MCP nyata tercakup dalam checklist manual. |
| Server MCP (HTTP) | Client Streamable HTTP berjalan **di dalam proses Nonius** (`rmcp` + `reqwest`/rustls), sehingga sandbox OS tidak membungkusnya. Tiap pemanggilan tool meminta approval jaringan satu kali; izin sesi tidak berlaku. Token dibaca dari environment saat load; URL approval menyembunyikan kredensial dan query, argumen diringkas sebagai nama field, ukuran, dan SHA-256. Start dibatasi 30 detik; proxy sistem dan HTTP/2 belum diaktifkan. `nonius-mcp`, `nonius-installer`, dan dependennya dikecualikan dari cross-check `just platforms` karena `aws-lc-sys` memerlukan compiler C target; native CI menutup target lain. |
| Clipboard | Native: arboard (macOS/Windows native; Linux X11/Wayland). Fallback OSC 52 dengan allowlist. Detail di `docs/KEYBINDINGS.md`. |
| Terminal | Filter `KeyEventKind::Press/Repeat` (Windows mengirim Release). Windows: tidak ada `Event::Paste` → paste-burst. Deteksi warna dan lebar Unicode. Konsol legacy terbatas, Windows Terminal dianjurkan. |
| Sinyal | Ctrl+C di raw mode datang sebagai key event di semua OS. `SIGTERM`/`SIGHUP` hanya Unix; Windows pakai handler konsol (mis. `tokio::signal`). |
| Kredensial | `keyring` (Keychain, Credential Manager, Secret Service). Linux tanpa Secret Service → file dengan izin `0600`; `chmod` hanya di `#[cfg(unix)]`, di Windows andalkan ACL direktori pengguna. |
| Git (checkpoint) | Memerlukan `git`. Di Windows, Nonius menyimpan path kanonis dan meneruskan path drive atau UNC biasa ke Git. Path dalam indeks Git memakai pemisah `/`. |
| Encoding | UTF-8 di mana-mana (file, output proses, log). |

### Catatan AppContainer Windows

AppContainer tetap dapat membaca sumber daya sistem yang diizinkan Windows. Launcher memakai stdio
proses induk dan mempertahankan status keluar. `NONIUS_WORKSPACE` menunjuk salinan privat.
Gunakan path relatif untuk file workspace. `workspace-write` menerapkan perubahan isi file
dan direktori setelah proses selesai jika versi asal masih cocok. Junction, symlink, dan
perubahan tipe file/direktori dikecualikan dari penerapan. Penghentian paksa launcher dapat
meninggalkan salinan privat di direktori sementara pengguna tanpa menerapkan perubahan. Wrapper `.cmd` dan `.bat` memerlukan executable
native yang mendasarinya. Beberapa runtime dapat gagal saat inisialisasi karena ACL atau izin IPC,
termasuk `cmd.exe` pada pengujian upstream. [Dokumentasi AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/createprocessinsandbox)
· [Kompatibilitas sandboxrs-windows](https://docs.rs/crate/sandboxrs-windows/0.1.1/source/README.md)

## 4. Daftar uji manual lintas OS (dijalankan manusia)

macOS (Apple Silicon), Windows 11 (Windows Terminal + konsol legacy), Linux (GNOME/XFCE Terminal):
- [ ] `nonius exec` mengedit file berakhir baris CRLF dan hasilnya tetap CRLF (Windows)
- [ ] Tool `shell` menjalankan perintah, lalu batal (Ctrl+C) membunuh proses anak (cek Task Manager/`ps`)
- [ ] Nama file dengan spasi dan karakter Unicode di `@path`
- [ ] Picker izin menampilkan tujuan kanonis untuk file eksternal dan navigasi workspace. Ulangi setelah membuka kembali Nonius untuk menguji trust persisten.
- [ ] Install MCP via `npx` berhasil (Windows: `npx.cmd`)
- [ ] Server MCP HTTP remote dengan Bearer token: `list_tools` dan satu `call_tool` berhasil, server tanpa token menampilkan pesan autentikasi
- [ ] `/doctor` menampilkan OS, shell, sandbox aktif, dan kapabilitas clipboard dengan benar
- [ ] Windows AppContainer: jalankan executable native lewat kedua policy. Uji baca workspace,
  batas tulis workspace, tulis di luar workspace, jaringan publik dan loopback, serta pembatalan proses turunan.
- [ ] Windows AppContainer: uji handshake MCP stdio dan propagasi exit code shell.
- [ ] Checklist copy/paste TUI di `docs/KEYBINDINGS.md` §10
