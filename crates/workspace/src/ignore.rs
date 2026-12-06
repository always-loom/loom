//! Aturan pengecualian untuk indeks workspace.
use ::ignore::{Walk, WalkBuilder};
use std::path::Path;

pub fn walk(root: &Path) -> Walk {
    WalkBuilder::new(root)
        .standard_filters(true)
        .add_custom_ignore_filename(".loomignore")
        .follow_links(false)
        .build()
}
