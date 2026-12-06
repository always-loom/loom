//! Model catalog (context window, capabilities, pricing) and token estimation.
//!
//! Prices are intentionally not hard-coded: populate them through `Catalog::register` from config
//! because prices change frequently. Without a price, `cost_usd` returns `None`.
mod catalog;
mod tokens;

pub use catalog::{Catalog, ModelInfo};
pub use tokens::{estimate_prompt_tokens, estimate_tokens, should_compact};
