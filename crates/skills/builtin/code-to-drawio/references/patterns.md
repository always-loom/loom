# Pola Kontrol Alur → Flowchart

Panduan memetakan konstruksi kode ke node/edge. Semua contoh memakai format spec JSON `code-to-drawio`. Anggap sumbu utama di `x ≈ 240`, jarak vertikal 90–110 px.

## 1. Urutan linear

```c
scanf("%d", &n);
n = n * 2;
printf("%d", n);
```

```
Mulai → Baca n → n = n * 2 → Cetak n → Selesai
```

Node: `terminator → io → process → io → terminator`, edge tanpa label.

Gabungkan beberapa assignment berurutan menjadi **satu** node (`i = 0<br>total = 0`).

---

## 2. If / If-Else

```python
if nilai >= 60:
    print("Lulus")
else:
    print("Gagal")
```

```
          ┌── Ya ──→ Cetak "Lulus" ──┐
nilai>=60 ?                          ├──→ Selesai
          └── Tidak → Cetak "Gagal" ─┘
```

JSON:

```json
{
  "nodes": [
    {"id":"c","label":"nilai >= 60 ?","shape":"decision","x":200,"y":130,"w":150,"h":80},
    {"id":"lulus","label":"Cetak \"Lulus\"","shape":"io","x":390,"y":260,"w":140,"h":50},
    {"id":"gagal","label":"Cetak \"Gagal\"","shape":"io","x":50,"y":260,"w":140,"h":50},
    {"id":"done","label":"Selesai","shape":"terminator","x":210,"y":370,"w":120,"h":50}
  ],
  "edges": [
    {"from":"c","to":"lulus","label":"Ya","exitX":1,"exitY":0.5,"entryX":0.5,"entryY":0},
    {"from":"c","to":"gagal","label":"Tidak","exitX":0,"exitY":0.5,"entryX":0.5,"entryY":0},
    {"from":"lulus","to":"done","exitX":0.5,"exitY":1,"entryX":1,"entryY":0.5},
    {"from":"gagal","to":"done","exitX":0.5,"exitY":1,"entryX":0,"entryY":0.5}
  ]
}
```

**If tanpa else**: edge `Tidak` langsung ke node setelah blok if (atau ke `Selesai`).

---

## 3. If - Else If - Else (rangkaian)

```cpp
if (skor >= 90) grade = 'A';
else if (skor >= 80) grade = 'B';
else grade = 'C';
```

Buat **decision berantai**. Decision kedua ditempatkan di cabang `Tidak` decision pertama, bukan di bawahnya. Gunakan label kondisi lengkap di tiap diamond (`skor >= 90 ?`, `skor >= 80 ?`).

---

## 4. Switch / Case

```javascript
switch (hari) {
  case 1: label = "Senin"; break;
  case 2: label = "Selasa"; break;
  default: label = "Hari lain";
}
```

- Satu decision `hari = ?` sebagai distributor.
- Satu edge per `case`, diberi label nilai case (`1`, `2`, `default`).
- Setiap cabang masuk ke process/assign lalu bergabung ke node `Cetak label`.
- `break` yang tidak diikuti edge khusus cukup diwakili pertemuan edge di node gabung.

Kalau case-nya lebih dari 5, pertimbangkan catatan `note` ringkas di samping decision agar diagram tidak terlalu lebar.

---

## 5. While / For

```python
while i < n:
    total += i
    i += 1
```

```
        ┌──────────────── Ya ──────────┐
        ↓                              │
   i < n ? ──Ya──→ total += i → i += 1 ┘
        │
      Tidak
        ↓
   Cetak total
```

Poin penting: **edge balik** dari node terakhir body ke decision. Gunakan `exitX/exitY`, `entryX/entryY`, dan `points` supaya garis tidak memotong node.

```json
{
  "from":"inc", "to":"cond",
  "exitX":0, "exitY":0.5, "entryX":0, "entryY":0.5,
  "points": [[170, 565], [170, 360]]
}
```

For loop diperlakukan sama: `for (i=0; i<n; i++)` → node inisialisasi `i = 0`, decision `i < n ?`, body, node `i++`, edge balik.

`do-while` berbeda: body **dijalankan dulu**, baru decision di bawahnya; edge balik dari decision ke awal body.

---

## 6. For-each

```cpp
for (int x : data) {
    if (x > 0) positif++;
}
```

Decision: `masih ada x ?` → `Ya`: `x = elemen berikutnya` → `x > 0 ?` → ... → balik ke `masih ada x ?`. `Tidak` → lanjut / Selesai.

---

## 7. Break, Continue, Return di dalam Loop

| Kode | Flowchart |
|---|---|
| `break` | Edge dashed dari titik break langsung ke node **setelah loop**. Label `break`. |
| `continue` | Edge dashed dari titik continue ke decision kondisi loop (atau ke node `i++` untuk for). Label `continue`. |
| `return expr` | Edge ke node `Selesai` / `end` dengan label `return expr`. Boleh ada beberapa node `end`. |

Contoh:

```json
{"from":"valid","to":"after_loop","label":"break","dashed":true}
```

---

## 8. Ternary / Short-circuit

```javascript
const out = x ? a : b;
if (user && user.active) { ... }
```

- Ternary → satu decision `x ?` dengan dua cabang assignment yang bertemu lagi.
- `&&` / `||` → **satu** decision dengan label ekspresi penuh bila hasilnya hanya menentukan cabang. Pecah jadi dua decision hanya jika short-circuit mengubah efek samping (misal ada pemanggilan fungsi di operand kanan).

---

## 9. Pemanggilan Fungsi / Rekursi

```cpp
int f = faktorial(n);
```

Gunakan shape `function` / `subroutine` dengan label `faktorial(n)`. Jangan membuka isi fungsi di halaman yang sama — buat **halaman terpisah** lewat `pages` jika fungsi itu penting.

Rekursi: node `function` dengan label `faktorial(n-1)` + edge balik ke decision basis (`n == 0 ?`). Tambahkan node `note` jika perlu menjelaskan base case.

---

## 10. Try / Catch / finally

```
Mulai → [blok try: proses...] → berhasil? 
   Ya → finally → Selesai
   Tidak → tangani error (shape process merahmuda/subroutine) → finally → Selesai
```

Gunakan decision `exception ?` setelah blok try, edge `Ya` ke `catch`, `Tidak` langsung ke `finally`. `throw` memakai edge dashed ke decision tersebut.

---

## 11. Input / Output

| Kode | Shape | Label contoh |
|---|---|---|
| `scanf`, `cin >>`, `input()` | `io` | `Baca n` |
| `printf`, `cout <<`, `print`, `console.log` | `io` | `Cetak hasil` |
| Baca file / query DB | `data` | `Baca data.csv` |
| `return` | `end` | `return 0` / `return faktorial` |

---

## 12. Node yatim dan percabangan yang bertemu

Setiap cabang yang tidak mengakhiri program harus **bertemu lagi** di satu node (`Cetak hasil`, `Selesai`, atau node sebelum loop berikutnya). Hindari dua edge masuk ke diamond yang sama tanpa label yang jelas — itu membingungkan saat dibaca.

## Checklist Pemetaan

- [ ] Titik masuk punya node `Mulai` (`terminator`).
- [ ] Semua kondisi menjadi `decision` dengan label yang bisa dibaca manusia.
- [ ] Cabang decision berlabel `Ya`/`Tidak` (atau `true`/`false`, konsisten).
- [ ] Loop punya edge balik yang jelas dan tidak menimpa node lain.
- [ ] `break`/`continue`/`return`/`throw` punya edge khusus, bukan dipadatkan ke proses biasa.
- [ ] Pemanggilan fungsi memakai shape `function`, bukan `process`.
- [ ] Tidak ada node yang tidak bisa dicapai dari `Mulai`.
