# Distribusi installer melalui website Nonius

Domain produksi **usenonius.my.id** saat audit merespons dari Next.js di Vercel.
Checkout tersebut bernama `nonius-web`. Checkout Laravel `nonius-landing` juga
tersedia. Terapkan kontrak yang sama bila Laravel mengambil alih domain.

## Kontrak endpoint

- `GET` dan `HEAD` pada `/install.sh` dan `/install.ps1` mengembalikan
  HTTP 200 langsung. Badan GET adalah byte skrip asli, dan HEAD tanpa badan.
- Kirim `Content-Type: text/plain; charset=utf-8`,
  `X-Content-Type-Options: nosniff`, dan `Cache-Control: public, max-age=300`.
- Sajikan melalui jalur publik di luar locale, sesi, CSRF, dan mode pemeliharaan.
  Kecualikan kedua URL dari tantangan bot yang mengembalikan HTML.
- Publikasikan kedua skrip sejak bootstrap. Saat belum ada rilis, installer
  menjelaskan keadaan tersebut setelah permintaan `SHA256SUMS`.

## Salin versi dan verifikasi

Dari checkout Nonius, salin bootstrap sebelum ada rilis, atau salin salinan
bertag setelah aset tersedia.

```sh
python3 scripts/sync_website_installers.py /path/to/nonius-web

gh release download vX.Y.Z --repo koff1ee/nonius --dir release-assets \
  --pattern install.sh --pattern install.ps1 --pattern SHA256SUMS
python3 scripts/sync_website_installers.py /path/to/nonius-web --release-assets release-assets
```

Helper membandingkan checksum kedua skrip dengan manifest rilis sebelum menulis.
Untuk Next.js, file publik dan metadata halaman Download berasal dari operasi
yang sama. Sertakan keduanya dalam deploy website. Untuk Laravel, tambahkan
`--laravel` ke helper. Daftarkan dua rute tetap di luar grup `web` dan `/{locale}`.
Gunakan response file dari `storage/app/installers` dan baca
`storage/app/installers/checksums.json` pada halaman Download. Hindari parameter
path yang dapat memilih file lain.

Di admin **Installation methods**, masukkan metode berikut dengan urutan
per sistem. Gunakan label yang menyebut lingkungan eksekusinya.

| OS | Label | Urutan | Perintah |
|---|---|---:|---|
| Linux | Shell (Linux / WSL) | 1 | `curl -fsSL https://usenonius.my.id/install.sh \| sh` |
| macOS | Shell (macOS) | 1 | `curl -fsSL https://usenonius.my.id/install.sh \| sh` |
| Windows | PowerShell | 1 | `powershell -ExecutionPolicy ByPass -c "irm https://usenonius.my.id/install.ps1 \| iex"` |
| Windows | Git Bash / MSYS2 / Cygwin | 2 | `curl -fsSL https://usenonius.my.id/install.sh \| sh` |

Tampilkan digest kedua skrip, tautan GitHub Releases dan `SHA256SUMS`, dan
cara memeriksa arsip. Di Next.js, seed menyediakan metode awal tanpa
menimpa perintah yang sudah dikonfigurasi admin.

Periksa respons setelah deploy dari luar sesi admin dan tanpa mengikuti redirect.

```sh
for name in install.sh install.ps1; do
  curl -fsSI "https://usenonius.my.id/$name"
  curl -fsS "https://usenonius.my.id/$name" | sha256sum
done
```

Kedua hash harus sama dengan manifest dan checksum yang terlihat di halaman
Download. Uji juga perintah sesuai OS dan respons tanpa User-Agent browser.
