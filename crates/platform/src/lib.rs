//! Kode spesifik OS yang bisa diuji di Linux: fungsi murni yang menerima `Os`/`PathStyle`/`ShellKind`
//! sebagai parameter (bukan `cfg!` di dalam logika), plus pembungkus tipis untuk bagian yang
//! memang harus memakai API OS. Lihat `docs/PLATFORMS.md`.
pub mod dirs;
pub mod os;
pub mod paths;
pub mod process;
pub mod shell;
pub mod terminal;
