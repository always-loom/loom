//! Extract bounded text from PDF data for models without native PDF support.

use std::sync::mpsc;
use std::time::Duration;

use crate::{text, AttachmentError, Result};

const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;
const PDF_EXTRACT_TIMEOUT: Duration = Duration::from_secs(10);

pub fn extract_text(data: &[u8], max_chars: usize) -> Result<String> {
    extract_text_with_timeout(data, max_chars, PDF_EXTRACT_TIMEOUT)
}

fn extract_text_with_timeout(data: &[u8], max_chars: usize, timeout: Duration) -> Result<String> {
    if data.len() > MAX_PDF_BYTES {
        return Err(AttachmentError::TooLarge {
            size: data.len() as u64,
            limit: MAX_PDF_BYTES as u64,
        });
    }
    if data.is_empty() {
        return Err(AttachmentError::Invalid("PDF data is empty".into()));
    }
    let owned = data.to_vec();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nonius-pdf-extract".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&owned));
            let _ = tx.send(result);
        })
        .map_err(|error| {
            AttachmentError::Invalid(format!("could not spawn PDF worker: {error}"))
        })?;
    let content = match rx.recv_timeout(timeout) {
        Ok(Ok(Ok(text))) => text,
        Ok(Ok(Err(error))) => {
            return Err(AttachmentError::Invalid(format!(
                "could not extract PDF text: {error}"
            )));
        }
        Ok(Err(_)) => {
            return Err(AttachmentError::Invalid(
                "PDF extraction panicked on malformed input".into(),
            ));
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            return Err(AttachmentError::Invalid(format!(
                "PDF extraction timed out after {}s",
                timeout.as_secs()
            )));
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            return Err(AttachmentError::Invalid(
                "PDF extraction worker exited unexpectedly".into(),
            ));
        }
    };
    let content = text::truncate(&content, max_chars);
    if content.trim().is_empty() {
        return Err(AttachmentError::Invalid(
            "PDF contains no extractable text".into(),
        ));
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_and_malformed_pdf_without_panic() {
        assert!(matches!(
            extract_text(b"", 100),
            Err(AttachmentError::Invalid(_))
        ));
        assert!(matches!(
            extract_text(b"not a pdf at all", 100),
            Err(AttachmentError::Invalid(_))
        ));
    }
}
