# Referensi Format .drawio (mxGraph XML)

File `.drawio` adalah file XML dengan root `<mxfile>`. Format ini dipakai oleh draw.io / diagrams.net. **Jangan menulis XML ini manual** — pakai `scripts/drawio_gen.py`. Dokumen ini hanya untuk memahami apa yang dihasilkan dan apa saja field yang bisa dipakai di spec JSON.

## Struktur Dasar

```xml
<?xml version="1.0" encoding="UTF-8"?>
<mxfile host="app.diagrams.net" modified="..." agent="..." version="..." type="device">
  <diagram id="diagram-1" name="faktorial">
    <mxGraphModel dx="1420" dy="820" grid="1" gridSize="10" ...>
      <root>
        <mxCell id="0" />
        <mxCell id="1" parent="0" />
        <!-- semua node dan edge di sini, parent="1" -->
      </root>
    </mxGraphModel>
  </diagram>
</mxfile>
```

- `mxCell id="0"` dan `id="1"` **wajib** ada (root graph).
- Setiap `<diagram>` = satu halaman. Spec `pages` array → satu diagram per elemen.
- `diagram@name` = nama tab di draw.io.

## Spec JSON — Bentuk Umum

```json
{
  "title": "Judul Diagram",
  "pages": [
    {
      "name": "nama_halaman",
      "nodes": [ ... ],
      "edges": [ ... ]
    }
  ]
}
```

Boleh juga spec tanpa `pages` (ditransformasi jadi satu halaman):

```json
{ "title": "Faktorial", "nodes": [...], "edges": [...] }
```

## Field Node

| Field | Wajib | Tipe | Arti |
|---|---|---|---|
| `id` | ya | string | Unik per halaman. Dipakai edge sebagai `from`/`to`. Pakai huruf/angka/underscore. |
| `label` | tidak | string | Teks di dalam shape. `<br>` dibuat baris baru. Generator melakukan escaping XML. |
| `shape` | tidak | string | Lihat tabel shape. Default `process`. |
| `x`, `y` | ya | number | Posisi kiri-atas dalam pixel. |
| `w`, `h` | ya | number | Ukuran dalam pixel. |
| `style` | tidak | string | Timpa style bawaan shape (style draw.io apa pun). |

## Field Edge

| Field | Wajib | Tipe | Arti |
|---|---|---|---|
| `from` | ya | string | `id` node asal. |
| `to` | ya | string | `id` node tujuan. |
| `label` | tidak | string | Teks di tengah edge (`Ya`, `Tidak`, `true`, `i < n`, `return 0`). |
| `shape` | — | — | (edge tidak punya shape) |
| `exitX`, `exitY` | tidak | number | Titik keluar dari sisi node asal (0..1). Contoh `1, 0.5` = kanan-tengah. |
| `entryX`, `entryY` | tidak | number | Titik masuk ke node tujuan (0..1). |
| `points` | tidak | `[[x,y], ...]` | Waypoint untuk edge balik / belokan. |
| `dashed` | tidak | boolean | Edge putus-putus (misal alur `break`/`continue`/`throw`). |
| `style` | tidak | string | Timpa seluruh style edge. |

Port yang sering dipakai:

| Posisi | `exitX/entryX` | `exitY/entryY` |
|---|---|---|
| Atas-tengah | 0.5 | 0 |
| Bawah-tengah | 0.5 | 1 |
| Kiri-tengah | 0 | 0.5 |
| Kanan-tengah | 1 | 0.5 |

## Daftar Shape dan Style Bawaan

| `shape` | Nama | Style kunci | Dipakai untuk |
|---|---|---|---|
| `terminator` / `start` | Oval hijau | `ellipse;fillColor=#d5e8d4` | `Mulai` |
| `end` | Oval merah | `ellipse;fillColor=#f8cecc` | `Selesai`, node `return` |
| `process` | Kotak biru | `fillColor=#dae8fc` | Proses, assignment, inisialisasi |
| `decision` | Belah ketupat kuning | `rhombus;fillColor=#fff2cc` | `if`, `switch`, kondisi loop, ternary |
| `io` | Parallelogram ungu | `shape=parallelogram` | input/output: `scanf`, `cin`, `input()`, `print` |
| `data` | Silinder abu | `shape=cylinder3` | Penyimpanan, file, database, array besar |
| `subroutine` / `function` | Kotak oranye | `fillColor=#ffe6cc` | Pemanggilan fungsi / prosedur |
| `note` | Catatan kuning | `shape=note` | Anotasi, asumsi, penjelasan tambahan |

Contoh label dengan baris baru:

```json
{"id":"init","label":"i = 0<br>total = 0","shape":"process","x":200,"y":120,"w":160,"h":60}
```

## Edge Style Bawaan Generator

```
edgeStyle=orthogonalEdgeStyle;rounded=0;orthogonalLoop=1;jettySize=auto;
html=1;endArrow=block;endFill=1;endSize=8;
```

Jika `dashed: true`, ditambahkan `dashed=1`. Jika `exitX` ada, ditambahkan `exitX=...;exitY=...;`, demikian pula `entryX/entryY`.

## Multi-halaman

Satu file `.drawio` bisa berisi banyak `<diagram>`. Gunakan ini kalau kode sumber punya beberapa fungsi penting:

```json
{
  "title": "Program Nilai",
  "pages": [
    {"name": "main", "nodes": [...], "edges": [...]},
    {"name": "hitung_rata_rata", "nodes": [...], "edges": [...]},
    {"name": "grade", "nodes": [...], "edges": [...]}
  ]
}
```

## Escaping dan Karakter Khusus

- Generator memakai `xml.etree.ElementTree`, jadi `&`, `<`, `>`, `"` di `label` otomatis di-escape.
- `<br>` sengaja ditulis apa adanya di `label`; dengan `html=1`, draw.io merendernya sebagai baris baru.
- Hindari emoji atau simbol yang tidak perlu. Pakai teks sederhana agar SVG/PDF hasil ekspor rapi.

## Cara Buka di draw.io Web

1. Buka <https://app.diagrams.net>.
2. Pilih **File → Open From → Device** (atau drag file `.drawio` langsung ke kanvas).
3. Diagram tampil dengan tab sesuai `diagram@name`.
4. Ekspor: **File → Export as → PNG / SVG / PDF / XML**.

Catatan: draw.io web tidak memerlukan akun untuk membuka dan mengekspor file lokal.

## Validasi yang Dilakukan Generator

- `nodes` harus array, tiap node punya `id`, `x`, `y`, `w`, `h`, dan `shape` yang dikenal.
- `id` tidak boleh duplikat dalam satu halaman.
- `from` dan `to` harus merujuk ke id node yang ada.
- `points` harus array pasangan `[x, y]`.
- Setelah ditulis, file di-parse ulang; gagal parse → error exit code 1.
