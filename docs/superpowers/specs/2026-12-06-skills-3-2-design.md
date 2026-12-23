# Desain 3.2 — skills `SKILL.md`

Tanggal: 6 Desember 2026
Status: selesai (6 Des 2026); hasil dan batasan ada di `docs/STATUS.md`.
Roadmap: Fase 3 (sub-iterasi 3.2)
Prasyarat: 3.1a–3.1c selesai; crate `nonius-skills` diimplementasikan.

## Tujuan

Memungkinkan pengguna dan pemilik proyek memberi instruksi tambahan kepada agent lewat file
`SKILL.md`, tanpa menambah tool ke model untuk setiap skill:

- Indeks skill dimuat saat sesi dibuat: hanya `name` dan `description` masuk prompt awal.
- Isi skill dimuat hanya saat relevan, lewat tool `skill` yang dipanggil model atau lewat
  `nonius skills load <name>` untuk pemeriksaan manual.
- Dua lokasi: global `~/.nonius/skills/<nama>/SKILL.md` dan proyek `<workspace>/.nonius/skills/<nama>/SKILL.md`.
  Skill proyek menimpa skill global dengan nama sama.

## Format

```
---
name: ringkas-kode
description: Membuat ringkasan perubahan kode yang singkat dan padat.
disable-model-invocation: false
---

Instruksi lengkap skill...
```

- Frontmatter adalah subset YAML sederhana: baris `key: value` berskalar, komentar baris penuh,
  nilai kutip tunggal/dobel, dan boolean untuk `disable-model-invocation`. Multi-line string,
  nested mapping, dan field unknown ditolak dengan pesan jelas.
- Wajib: `name` (1–128 karakter, tanpa whitespace/karakter path), `description` (1–1024 karakter,
  satu baris). Opsional: `disable-model-invocation` (default `false`).
- Isi (body) wajib tidak kosong. Body dibaca ulang saat dimuat, sehingga edit file langsung
  dipakai tanpa restart sesi.
- Batas: maksimal 512 KiB per file `SKILL.md`; skill valid maksimal 512 (indeks tidak memotong,
  prompt memotong daftar ke 200 entri dengan catatan).

## Indexing dan pemuatan

- `SkillIndex::load(roots)` membaca sub-directory langsung di setiap root. Root yang tidak ada
  dianggap kosong; root yang ada tapi bukan direktori atau tidak bisa dibaca adalah error.
- Nama skill unik; jika duplikat, root yang lebih akhir menang (proyek setelah global).
- Skill invalid: diabaikan untuk pemakaian, ditambahkan sebagai warning; satu skill rusak tidak
  menggagalkan sesi. Warning ditampilkan oleh `nonius skills list`.
- Skill dengan `disable-model-invocation: true` tetap terlihat di `nonius skills list` tapi tidak
  masuk indeks model/prompt dan tidak bisa dimuat lewat tool `skill`.
- `SkillIndex::load_content(name)` membaca ulang file, memvalidasi frontmatter, dan menolak bila
  nama file sudah tidak sama dengan entri (skill diedit nama-nya). Isi dikembalikan apa adanya
  setelah `trim()`.
- Urutan deterministik: nama skill ascending (BTreeMap).

## Integrasi

- `crates/prompt`: `PromptBuilder::with_skills(&SkillIndex)` menambahkan bagian `# Skills` bila
  ada skill aktif:
  ```
  # Skills
  The following skills are available. Call the `skill` tool with the exact name to load its full
  instructions. Load a skill only when its description is relevant to the task.
  - nama — deskripsi
  ```
  Bila tidak ada skill aktif, bagian tidak ditambahkan (prompt default tidak berubah).
- `crates/tools`: tool `skill` dengan argumen `{ "name": "..." }`. Tool ini hanya di-register
  bila ada skill aktif. Isi skill dikembalikan sebagai data tool; izin/sandbox tetap berlaku untuk
  tool lain yang dipanggil setelahnya.
- `crates/core`: `CoreBuilder::skills_index()` memuat global + proyek; `Core` menyimpan indeks dan
  mendaftarkan `SkillTool`; `AgentRunner` menerima indeks untuk prompt. Mode Plan tidak punya tool,
  jadi skill tidak dimuat otomatis di mode itu.
- `frontends/cli`: `nonius skills list` dan `nonius skills load <name>` untuk inspeksi tanpa agent.

## Keamanan dan batasan

- Skill adalah instruksi dari filesystem, bukan kode yang dieksekusi oleh Nonius. Skill proyek bisa
  berasal dari repo pihak ketiga; pengguna tetap perlu meninjau isinya. Tidak ada install jarak jauh
  di 3.2 (itu 3.5).
- Isi skill tidak disisipi ke tool call lain secara otomatis; hanya dikembalikan saat model meminta
  nama yang ada. Tool tetap melewati permission/sandbox seperti biasa.
- Tidak ada keyring, jaringan, atau dependensi baru selain `thiserror`.
- Skill tidak boleh menimpa instruksi sistem; aturan "data vs instruksi" tetap berlaku.

## Tes yang diminta

1. Parser frontmatter: valid, kutip, komentar, CRLF, boolean opsional; gagal bila kurang
   frontmatter/penutup, field wajib, field unknown, duplikat key, nama/description tidak valid,
   body kosong, atau nilai kompleks.
2. Index: dua root, proyek menimpa global, urutan nama, skill dinonaktifkan, file rusak menghasilkan
   warning tidak menggagalkan load, root bukan direktori error.
3. `load_content`: isi terbaru setelah edit, nama berubah ditolak, skill nonaktif/unknown error.
4. Tool `skill`: definisi, memuat skill valid, argumen salah, nama unknown, skill nonaktif.
5. Prompt: bagian Skills muncul bila ada skill aktif, tidak muncul bila kosong/only disabled.
6. Core: `CoreBuilder::skills_index()` menggabungkan global dan proyek.
7. CLI: parsing `nonius skills list|load` dan render daftar/muat.

## Batasan 3.2

- Tanpa skill dari plugin/marketplace, URL jarak jauh, atau instalasi otomatis.
- Tidak ada perintah `/skills` di TUI; inspeksi lewat CLI dan tool agent.
- Skill bukan mekanisme hook/command; efek eksekusinya tetap melalui tool biasa dan approval.
