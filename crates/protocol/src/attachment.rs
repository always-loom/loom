//! Attachments in user input (from paste/@mention).
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Attachment {
    /// Raw image data (for example, from the clipboard).
    Image { mime: String, data: Vec<u8> },
    /// A document sent inline to providers with native document support (for example, a PDF).
    Document {
        mime: String,
        filename: String,
        data: Vec<u8>,
    },
    /// Plain text extracted from a file, used when the model or provider cannot take the raw file.
    Text { filename: String, content: String },
    /// File di disk, direferensikan lewat `@path`.
    File { path: PathBuf },
}
