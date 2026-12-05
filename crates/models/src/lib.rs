//! Katalog model (jendela konteks, kemampuan, harga) dan estimasi token.
//!
//! Harga sengaja TIDAK di-hardcode: isi lewat `Catalog::register` dari config,
//! karena harga sering berubah. Tanpa harga, `cost_usd` mengembalikan `None`.
mod catalog;
mod tokens;

pub use catalog::{Catalog, ModelInfo};
pub use tokens::{estimate_tokens, should_compact};
