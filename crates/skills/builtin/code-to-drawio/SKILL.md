---
name: "code-to-drawio"
description: "Konversi kode sumber (C, C++, Python, JavaScript, Java, Go, Rust, PHP, dll) menjadi flowchart .drawio yang bisa dibuka dan diedit di draw.io web (app.diagrams.net). Pakai saat user meminta diagram alur, flowchart, atau file .drawio dari kode."
---

# Code to Draw.io

## Overview

Skill ini mengubah **kode sumber yang dibaca dan dipahami AI** menjadi **file `.drawio` valid** yang bisa langsung dibuka di <https://app.diagrams.net> (draw.io web) lewat **File → Open From → Device**, atau dengan drag-and-drop file ke kanvas.

Prinsip utama: **AI bertugas memahami kontrol alur kode**, bukan menulis XML mentah. XML ditulis oleh script generator agar selalu valid dan rapi.

```
kode sumber → analisis AI → spec JSON → scripts/drawio_gen.py → file .drawio → draw.io web
```

## When to Use

Muat jika user menyebut: flowchart, diagram alur, diagram flowchart, `.drawio`, draw.io, diagrams.net, "ubah kode ini jadi diagram", "gambarkan alur program", "konversi fungsi ke flowchart".

Jangan dipakai untuk: diagram UML kelas / ERD / sequence (itu format dan notasi lain), atau sekadar menjelaskan kode tanpa membuat file.

## Aturan Keras

1. **Pahami dulu, baru gambar.** Baca kode sampai alur eksekusinya jelas: titik masuk, kondisi, loop, return, dan pemanggilan fungsi. Jangan menerjemahkan baris kode satu-per-satu menjadi kotak — itu menghasilkan flowchart yang berantakan dan tidak terbaca.
2. **Satu blok logika = satu node.** `if (a && b)` cukup satu decision dengan label `a && b ?`, bukan dua decision bersambung (kecuali short-circuit memang penting untuk alurnya).
3. **AI menulis JSON, script yang menulis XML.** Jangan pernah membuat file `.drawio` dengan mengetik `<mxfile>` manual. Selalu pakai `scripts/drawio_gen.py`.
4. **Jangan mengarang alur.** Jika suatu bagian kode tidak terbaca atau ambigu, tanyakan ke user. Lebih baik bertanya sekali di awal daripada menebak.
5. **Bahasa label mengikuti user.** Default: Indonesian (`Mulai`, `Selesai`, `Ya`, `Tidak`, `Baca n`, `Cetak hasil`). Kalau kode/konteksnya Inggris, pakai Inggris. Konsisten dalam satu diagram.
6. **Uji hasil.** Setelah generate, cek file ada dan XML bisa di-parse. Jangan laporkan selesai sebelum terverifikasi.

## Prosedur

### Langkah 1 — Tentukan ruang lingkup

- Jika user menyebut fungsi tertentu → diagramkan fungsi itu saja.
- Jika user memberi satu file tanpa menyebut fungsi → cek isi file. Bila ada `main` / `if __name__ == "__main__"` / entry point jelas, itu menjadi halaman utama. Fungsi penting lainnya boleh jadi halaman tambahan.
- Jika file berisi banyak fungsi tanpa entry point jelas → tanyakan mau yang mana, atau usulkan satu halaman per fungsi.
- Nama file outputdefault: `<nama_fungsi>.drawio` atau `<nama_file>_flowchart.drawio`, ditaruh di direktori yang sama dengan kode sumber (kecuali user menentukan lain).

### Langkah 2 — Baca dan petakan kode

Untuk setiap fungsi/entry point, catat:

- **Input/output**: parameter, `scanf`/`input()`/`cin`/`readline`, `printf`/`print`/`cout`/`return`.
- **Inisialisasi**: deklarasi + nilai awal → satu node process (gabungkan yang berurutan).
- **Kondisi**: `if`, `else if`, `switch`, ternary, `&&`/`||` yang mengubah alur → decision.
- **Loop**: `for`, `while`, `do-while`, `for-each` → decision + node proses + edge balik.
- **Transfer kontrol**: `return`, `break`, `continue`, `goto`, `throw` → edge keluar dari loop/fungsi dengan label.
- **Pemanggilan fungsi kompleks** → shape `subroutine`, bukan `process`.

Gunakan `references/patterns.md` sebagai panduan pemetaan dan contoh JSON untuk tiap pola.

### Langkah 3 — Rancang tata letak

- Alur **atas → bawah**.
- Jarak vertikal antar node: 90–110 px. Jarak horizontal cabang: 140–180 px.
- Decision: cabang `Ya` ke **kanan**, `Tidak` ke **kiri** (atau sebaliknya, tapi konsisten).
- Edge balik loop: pakai `exitX/exitY`, `entryX/entryY`, dan `points` agar tidak menimpa node.
- Node lebar maksimal ~200 px. Label panjang dipecah dengan `<br>`.
- Pusatkan node dengan `x` sekitar 200–300 sebagai sumbu utama.

### Langkah 4 — Tulis spec JSON

Buat file JSON sementara (mis. `/tmp/opencode/<nama>.flow.json`) dengan struktur:

```json
{
  "title": "Faktorial",
  "pages": [
    {
      "name": "faktorial",
      "nodes": [
        {"id": "start", "label": "Mulai", "shape": "terminator", "x": 240, "y": 40, "w": 120, "h": 50},
        {"id": "read",  "label": "Baca n", "shape": "io", "x": 240, "y": 130, "w": 120, "h": 50},
        {"id": "init",  "label": "i = 1<br>faktorial = 1", "shape": "process", "x": 230, "y": 220, "w": 140, "h": 60},
        {"id": "cond",  "label": "i <= n ?", "shape": "decision", "x": 230, "y": 320, "w": 140, "h": 80},
        {"id": "mul",   "label": "faktorial = faktorial * i", "shape": "process", "x": 400, "y": 450, "w": 170, "h": 50},
        {"id": "inc",   "label": "i = i + 1", "shape": "process", "x": 400, "y": 540, "w": 170, "h": 50},
        {"id": "print", "label": "Cetak faktorial", "shape": "io", "x": 70, "y": 450, "w": 140, "h": 50},
        {"id": "end",   "label": "Selesai", "shape": "terminator", "x": 90, "y": 540, "w": 100, "h": 50}
      ],
      "edges": [
        {"from": "start", "to": "read"},
        {"from": "read", "to": "init"},
        {"from": "init", "to": "cond"},
        {"from": "cond", "to": "mul", "label": "Ya", "exitX": 1, "exitY": 0.5, "entryX": 0.5, "entryY": 0},
        {"from": "mul", "to": "inc"},
        {"from": "inc", "to": "cond", "exitX": 0, "exitY": 0.5, "entryX": 0, "entryY": 0.5,
         "points": [[180, 565], [180, 360]]},
        {"from": "cond", "to": "print", "label": "Tidak", "exitX": 0, "exitY": 0.5, "entryX": 0.5, "entryY": 0},
        {"from": "print", "to": "end"}
      ]
    }
  ]
}
```

Detail semua field, shape, style, dan port ada di `references/mxgraph-format.md`.

### Langkah 5 — Generate file `.drawio`

```bash
python3 ~/.config/opencode/skills/code-to-drawio/scripts/drawio_gen.py \
  /tmp/opencode/nama.flow.json \
  /path/ke/faktorial.drawio
```

Script otomatis: escaping XML, generator ID unik, style per shape, geometri, port, waypoints, validasi endpoint edge, dan Parsing XML sebelum tulis. Jika script mengembalikan error, perbaiki JSON-nya (bukan mengedit XML hasil).

### Langkah 6 — Verifikasi dan lapor

- Cek file ada: `ls -l <output>.drawio`.
- Cek valid: `python3 -c "import xml.etree.ElementTree as E; E.parse('<output>.drawio'); print('OK')"`.
- Lapor singkat: path file, jumlah node/edge, halaman, dan cara buka di draw.io web.
- Instruksi buka: **File → Open From → Device** lalu pilih file, atau drag file ke <https://app.diagrams.net>. Untuk ekspor: **File → Export as → PNG / SVG / PDF**.

## Daftar File Skill

| File | Isi |
|---|---|
| `scripts/drawio_gen.py` | Renderer JSON → `.drawio` (tanpa dependency pihak ketiga) |
| `references/mxgraph-format.md` | Format XML draw.io, tabel shape/style, port, waypoints, multi-page |
| `references/patterns.md` | Pemetaan pola kode → node/edge + contoh JSON |
| `examples/faktorial.json` | Contoh spec siap pakai |
| `examples/faktorial.drawio` | Contoh hasil yang sudah digenerate (bisa jadi acuan) |

## Quality Check Sebelum Selesai

- [ ] Setiap `edge.from` / `edge.to` merujuk ke id node yang ada.
- [ ] Setiap decision punya minimal dua edge keluar berlabel (`Ya`/`Tidak` atau `true`/`false`).
- [ ] Semua loop punya edge balik; tidak ada node yatim.
- [ ] Tepat satu node `Mulai` dan minimal satu node `Selesai` per halaman (kecuali ada `return` ganda → boleh beberapa node akhir).
- [ ] Tidak ada label yang mengandung karakter yang salahEscape — serahkan ke generator.
- [ ] File `.drawio` berhasil di-parse dan bisa dibuka di draw.io web.
