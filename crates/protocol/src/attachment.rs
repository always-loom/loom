//! Attachments in user input (from paste/@mention).
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Attachment {
    /// Raw image data (for example, from the clipboard).
    Image { mime: String, data: Vec<u8> },
    /// File di disk, direferensikan lewat `@path`.
    File { path: PathBuf },
}
