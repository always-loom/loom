# Instalasi Nonius

Nonius memasang binary rilis ke direktori pengguna dan memeriksa SHA-256 sebelum
mengganti binary. Rilis stabil bisa dilihat di [GitHub Releases][releases].
Jika belum ada rilis untuk versi yang dipilih, installer akan melaporkan galat unduh.

## Pasang

Pada Linux, macOS, WSL, Git Bash, MSYS2, atau Cygwin:

```sh
curl -fsSL https://usenonius.my.id/install.sh | sh
```

WSL memasang binary Linux. Git Bash, MSYS2, dan Cygwin memasang `nonius.exe`.
Gunakan PowerShell pada Windows native (x64 atau ARM64):

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://usenonius.my.id/install.ps1 | iex"
```

Terminal interaktif menawarkan lokasi, perubahan PATH pengguna, dan wizard
`nonius setup`. Wizard memilih provider dan model serta menyimpan kredensial melalui
Nonius. Setelah instalasi, buka terminal baru dan jalankan `nonius --version` atau
`nonius setup`. Instalasi binary tidak memerlukan Rust, compiler C, atau administrator.

## Opsi dan lokasi

| Fungsi | POSIX sh | PowerShell | Environment |
|---|---|---|---|
| Versi rilis | `--version 0.1.0` | `-Version 0.1.0` | `NONIUS_VERSION` |
| Direktori binary | `--bin-dir DIR` | `-InstallDir DIR` | `NONIUS_INSTALL_DIR` |
| Lewati perubahan PATH | `--no-modify-path` | `-NoModifyPath` | `NONIUS_NO_MODIFY_PATH=1` |
| Pakai default tanpa prompt | `--yes`, `-y` | `-Yes` | |
| Mode linear tanpa prompt | `--non-interactive`, `--plain` | `-NonInteractive`, `-Plain` | `NONIUS_NONINTERACTIVE=1` |
| Lewati wizard | `--skip-setup` | `-SkipSetup` | `NONIUS_SKIP_SETUP=1` |
| Tinjau tanpa perubahan | `--dry-run` | `-DryRun` | |
| Pasang ulang | `--force` | `-Force` | |
| Copot binary dan PATH | `--uninstall` | `-Uninstall` | |
| Hapus juga data Nonius | `--purge` | `-Purge` | |
| Diagnostik dan hasil JSON | `--verbose`, `--json` | `-Verbose`, `-Json` | |
| Bantuan | `--help` | `-Help` | |

Data Nonius berada di `$NONIUS_HOME` dengan default `~/.nonius` atau
`%USERPROFILE%\.nonius`. Binary berada di subdirektori `bin` dan log di
`logs/install.log`. `CI` atau ketiadaan terminal menonaktifkan prompt.
`LC_ALL` atau `LANG` yang diawali `id` memilih pesan Indonesia.
`NO_COLOR=1` mematikan warna.

```sh
curl -fsSL https://usenonius.my.id/install.sh | sh -s -- --skip-setup --no-modify-path
curl -fsSL https://usenonius.my.id/install.sh | sh -s -- --version 0.1.0 --yes
```

Contoh dengan skrip PowerShell yang sudah diunduh:

```powershell
.\install.ps1 -Version 0.1.0 -SkipSetup -NoModifyPath
```

Kode keluar POSIX adalah 0 untuk sukses, 1 untuk galat umum, 2 untuk argumen,
3 untuk platform, 4 untuk unduhan, 5 untuk verifikasi, dan 130 untuk Ctrl+C.

## Periksa skrip dan arsip

Menyalurkan isi HTTPS ke shell menjalankan skrip segera. Untuk memeriksa isinya
terlebih dahulu, unduh sebagai berkas, tinjau teksnya, lalu jalankan.

```sh
curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fL https://usenonius.my.id/install.sh -o install.sh
less install.sh
sh install.sh
```

```powershell
Invoke-WebRequest -Uri https://usenonius.my.id/install.ps1 -OutFile install.ps1
Get-Content -LiteralPath .\install.ps1
.\install.ps1
```

Bandingkan SHA-256 skrip dengan [halaman Download][download]. Untuk instalasi manual,
pilih arsip target yang sesuai. Unduh `SHA256SUMS` dari tag yang sama lalu verifikasi
sebelum ekstraksi.

| Lingkungan | Perintah |
|---|---|
| GNU/Linux | `sha256sum -c SHA256SUMS --ignore-missing` |
| macOS | `shasum -a 256 NAMA_ARSIP` |
| PowerShell | `Get-FileHash -LiteralPath NAMA_ARSIP -Algorithm SHA256` |

Pada macOS dan Windows, cocokkan hasilnya dengan entri nama arsip dalam
`SHA256SUMS`. Instalasi otomatis memastikan entri cocok dan unik.
Checksum menguji integritas. Ambil checksum dan arsip dari rilis yang Anda percayai.

| Sistem | Target |
|---|---|
| Linux x64 dan ARM64 | `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` |
| macOS Intel dan Apple Silicon | `x86_64-apple-darwin`, `aarch64-apple-darwin` |
| Windows x64 dan ARM64 | `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` |

Rilis menyertakan salinan kedua skrip. Untuk memasang versi lama dengan skrip
dari tag tersebut, berikan versi eksplisit lewat `--version` atau `-Version`.

## Perbarui atau copot

Jalankan `nonius update` untuk memasang rilis stabil terbaru. Anda juga bisa
menjalankan installer lagi dengan direktori binary yang sama. Gunakan `--force`
atau `-Force` untuk memasang ulang versi saat ini.

```sh
sh install.sh --uninstall
sh install.sh --uninstall --purge
```

```powershell
.\install.ps1 -Uninstall
.\install.ps1 -Uninstall -Purge
```

Gunakan kembali pengaturan direktori kustom saat mencopot. Penghapusan data
memerlukan jawaban afirmatif atau `--yes` / `-Yes`. Tutup sesi Nonius yang sedang
berjalan agar Windows dapat membersihkan binary lama.

## Pemecahan masalah

- **Nonius belum ada di PATH.** Buka terminal baru. Periksa `command -v nonius`
  atau `Get-Command nonius`. Gunakan lokasi yang dicetak installer apabila
  pengelola profil atau kebijakan Windows mencegah perubahan otomatis.
- **HTTPS dan proxy.** Atur `HTTPS_PROXY` untuk jaringan yang memerlukannya.
  Pastikan penyimpanan CA mempercayai sertifikat proxy perusahaan. Biarkan
  verifikasi TLS aktif. `NONIUS_RELEASE_BASE` dapat menunjuk mirror HTTPS yang
  menyediakan susunan URL dan checksum yang sama.
- **Gatekeeper dan SmartScreen.** Pipeline memeriksa tanda tangan ad hoc pada
  binary macOS ARM64. Developer ID, notarization, Authenticode, dan atestasi
  penerbit belum dikonfigurasi. Unduhan browser dapat mendapat peringatan atau
  diblokir menurut kebijakan perangkat. Perilaku `Zone.Identifier`
  installer PowerShell perlu dikonfirmasi pada Windows. Gunakan `-Verbose`
  untuk melihat apakah stream tersebut ditemukan pada arsip yang diunduh.
- **WSL dan Windows.** Pemasangan WSL berasal dari lingkungan Linux. Pasang
  secara terpisah melalui PowerShell bila ingin memakai Nonius dari Windows.
- **Versi belum terbit.** Lihat daftar rilis dan ulangi dengan tag yang sudah
  tersedia. Rilis draft hanya dapat diambil dengan akses GitHub yang sesuai.

## Verifikasi rilis

Tag `vX.Y.Z` harus cocok dengan versi Cargo. Workflow
[Release Nonius](../.github/workflows/release.yml) membangun enam arsip dan
menyiapkan draft. Periksa job smoke draft, tinjau hasil uji manual, lalu
terbitkan sebagai pra-rilis uji. Workflow [smoke test](../.github/workflows/release-smoke.yml)
menjalankan pemasangan dari aset GitHub setelah publikasi. Lihat
[panduan sinkronisasi website](WEBSITE_PROMPT.md) untuk kedua endpoint installer.

### Daftar uji manual sebelum rilis publik

- [ ] macOS Apple Silicon dan Intel jika tersedia, termasuk Rosetta.
- [ ] Windows 11 dengan PowerShell 5.1 dan 7, Git Bash, serta WSL.
- [ ] Linux Ubuntu dan Alpine.
- [ ] Perintah dari website, PATH di terminal baru, dan `nonius --version`.
- [ ] Upgrade, pengulangan instalasi, uninstall, dan purge dengan konfirmasi.
- [ ] Proxy, Gatekeeper atau SmartScreen, dan `Zone.Identifier` pada NTFS.

[releases]: https://github.com/koff1ee/nonius/releases
[download]: https://usenonius.my.id/download
