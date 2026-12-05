//! Extract bounded text from PDF data for models without native PDF support.

use crate::{text, AttachmentError, Result};

pub fn extract_text(data: &[u8], max_chars: usize) -> Result<String> {
    let content = pdf_extract::extract_text_from_mem(data).map_err(|error| {
        AttachmentError::Invalid(format!("could not extract PDF text: {error}"))
    })?;
    let content = text::truncate(&content, max_chars);
    if content.trim().is_empty() {
        return Err(AttachmentError::Invalid(
            "PDF contains no extractable text".into(),
        ));
    }
    Ok(content)
}
