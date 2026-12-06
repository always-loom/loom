//! Public surface for the marketplace index and source parser.

pub mod index;
pub mod source;

pub use index::{MarketplaceIndex, MarketplacePlugin};
pub use source::{Source, SourceKind};
