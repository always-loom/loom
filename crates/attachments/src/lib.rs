//! Attachment detection and conversion: images, PDFs, office documents, and file paths.
pub mod detect;
pub mod image_resize;
pub mod limits;
pub mod office;
pub mod path_resolver;
pub mod pdf;

use nonius_protocol::attachment::Attachment;
use std::path::PathBuf;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, AttachmentError>;

#[derive(Debug, Error)]
pub enum AttachmentError {
    #[error("attachment path is unavailable: {0}")]
    Path(String),
    #[error("attachment is too large ({size} bytes; limit is {limit} bytes)")]
    TooLarge { size: u64, limit: u64 },
    #[error("unsupported or invalid attachment: {0}")]
    Invalid(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PreparedAttachment {
    Image {
        mime: String,
        data: Vec<u8>,
    },
    Pdf {
        mime: String,
        filename: String,
        data: Vec<u8>,
        extracted_text: String,
    },
    Text {
        filename: String,
        content: String,
    },
    Reference {
        path: PathBuf,
    },
}

impl PreparedAttachment {
    pub fn into_attachment(self, supports_pdf: bool) -> Attachment {
        match self {
            PreparedAttachment::Image { mime, data } => Attachment::Image { mime, data },
            PreparedAttachment::Pdf {
                mime,
                filename,
                data,
                extracted_text,
            } => {
                if supports_pdf {
                    Attachment::Document {
                        mime,
                        filename,
                        data,
                    }
                } else {
                    Attachment::Text {
                        filename,
                        content: extracted_text,
                    }
                }
            }
            PreparedAttachment::Text { filename, content } => {
                Attachment::Text { filename, content }
            }
            PreparedAttachment::Reference { path } => Attachment::File { path },
        }
    }
}

pub fn prepare_file(
    path: impl AsRef<std::path::Path>,
    workspace_root: impl AsRef<std::path::Path>,
    limits: &limits::AttachmentLimits,
) -> Result<PreparedAttachment> {
    let path = path_resolver::resolve_workspace_file(workspace_root, path)?;
    prepare_resolved_file(path, limits)
}

/// Prepare a file at the exact path selected by the user.
pub fn prepare_explicit_file(
    path: impl AsRef<std::path::Path>,
    limits: &limits::AttachmentLimits,
) -> Result<PreparedAttachment> {
    let path = std::fs::canonicalize(path.as_ref())
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.as_ref().display())))?;
    if !path.is_file() {
        return Err(AttachmentError::Path(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    prepare_resolved_file(path, limits)
}

/// Prepare the canonical file after approval and reject it if the target changed.
pub fn prepare_verified_file(
    path: PathBuf,
    limits: &limits::AttachmentLimits,
) -> Result<PreparedAttachment> {
    if std::fs::canonicalize(&path).ok().as_ref() != Some(&path) {
        return Err(AttachmentError::Path("file changed after approval".into()));
    }
    let file = std::fs::File::open(&path)
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.display())))?;
    prepare_verified_file_from_handle(path, file, limits)
}

pub fn prepare_verified_file_from_handle(
    path: PathBuf,
    file: std::fs::File,
    limits: &limits::AttachmentLimits,
) -> Result<PreparedAttachment> {
    let metadata = file
        .metadata()
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.display())))?;
    if !metadata.is_file() {
        return Err(AttachmentError::Path(
            "attachment is not a regular file".into(),
        ));
    }
    limits.validate_file_size(metadata.len())?;
    if !metadata.is_file() {
        return Err(AttachmentError::Path(
            "attachment is not a regular file".into(),
        ));
    }
    let bytes = read_bounded_file(file, &path, limits.max_file_bytes)?;
    let prepared = prepare_resolved_bytes(path, bytes, limits)?;
    redact_prepared_secrets(prepared)
}

fn redact_prepared_secrets(prepared: PreparedAttachment) -> Result<PreparedAttachment> {
    let scanner = nonius_security::secrets::SecretScanner::new()
        .map_err(|error| AttachmentError::Invalid(format!("secret scanner failed: {error}")))?;
    Ok(match prepared {
        PreparedAttachment::Pdf {
            mime,
            filename,
            data,
            extracted_text,
        } => {
            let extracted_text = if scanner.contains_secret(&extracted_text) {
                scanner.redact(&extracted_text)
            } else {
                extracted_text
            };
            PreparedAttachment::Pdf {
                mime,
                filename,
                data,
                extracted_text,
            }
        }
        PreparedAttachment::Text { filename, content } => {
            let content = if scanner.contains_secret(&content) {
                scanner.redact(&content)
            } else {
                content
            };
            PreparedAttachment::Text { filename, content }
        }
        other => other,
    })
}

fn prepare_resolved_file(
    path: PathBuf,
    limits: &limits::AttachmentLimits,
) -> Result<PreparedAttachment> {
    let file = std::fs::File::open(&path)
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.display())))?;
    let metadata = file
        .metadata()
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.display())))?;
    limits.validate_file_size(metadata.len())?;
    prepare_resolved_bytes(
        path.clone(),
        read_bounded_file(file, &path, limits.max_file_bytes)?,
        limits,
    )
}

fn prepare_resolved_bytes(
    path: PathBuf,
    bytes: Vec<u8>,
    limits: &limits::AttachmentLimits,
) -> Result<PreparedAttachment> {
    let kind = detect::detect(&path);
    if kind == detect::AttachmentKind::Unsupported {
        return Ok(PreparedAttachment::Reference { path });
    }
    let filename = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "attachment".into());
    match kind {
        detect::AttachmentKind::Image { mime: _ } => Ok(PreparedAttachment::Image {
            mime: "image/png".into(),
            data: image_resize::resize_image(
                &bytes,
                limits.max_image_dimension,
                limits.max_image_pixels,
                limits.max_image_bytes,
            )?,
        }),
        detect::AttachmentKind::Pdf => {
            let extracted_text = pdf::extract_text(&bytes, limits.max_text_chars)?;
            Ok(PreparedAttachment::Pdf {
                mime: "application/pdf".into(),
                filename,
                data: bytes,
                extracted_text,
            })
        }
        detect::AttachmentKind::Word => Ok(PreparedAttachment::Text {
            filename,
            content: office::extract_word_text(&bytes, limits.max_text_chars)?,
        }),
        detect::AttachmentKind::Spreadsheet => Ok(PreparedAttachment::Text {
            filename,
            content: office::extract_spreadsheet_text_from_bytes(&bytes, limits)?,
        }),
        detect::AttachmentKind::Csv => Ok(PreparedAttachment::Text {
            filename,
            content: office::extract_csv_text(&bytes, limits.max_text_chars)?,
        }),
        detect::AttachmentKind::Text => Ok(PreparedAttachment::Text {
            filename,
            content: text::extract_text(&bytes, limits.max_text_chars)?,
        }),
        detect::AttachmentKind::Unsupported => Ok(PreparedAttachment::Reference { path }),
    }
}

fn read_bounded_file(file: std::fs::File, path: &std::path::Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", path.display())))?;
    if bytes.len() as u64 > limit {
        return Err(AttachmentError::TooLarge {
            size: bytes.len() as u64,
            limit,
        });
    }
    Ok(bytes)
}

pub mod text {
    use crate::{AttachmentError, Result};

    pub fn extract_text(bytes: &[u8], max_chars: usize) -> Result<String> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| AttachmentError::Invalid(format!("text is not UTF-8: {error}")))?;
        Ok(truncate(text, max_chars))
    }

    pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
        let mut chars = text.chars();
        let prefix = chars.by_ref().take(max_chars).collect::<String>();
        if chars.next().is_some() {
            format!("{prefix}\n[Attachment text truncated]")
        } else {
            prefix
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn caps_extracted_text_at_character_boundaries() {
            assert_eq!(
                extract_text("a🦀c".as_bytes(), 2).unwrap(),
                "a🦀\n[Attachment text truncated]"
            );
            assert!(extract_text(&[0xff], 10).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn preserves_custom_extension_as_a_file_reference() {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "nonius-custom-attachment-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("sample.customext");
        fs::write(&file, b"custom format").unwrap();

        let prepared = prepare_file(&file, &root, &limits::AttachmentLimits::default()).unwrap();
        assert_eq!(
            prepared,
            PreparedAttachment::Reference {
                path: fs::canonicalize(&file).unwrap(),
            }
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_file_preparation_accepts_selected_files_outside_workspace() {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "nonius-explicit-attachment-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("external.txt");
        fs::write(&file, b"selected text").unwrap();
        let prepared = prepare_explicit_file(&file, &limits::AttachmentLimits::default()).unwrap();
        assert_eq!(
            prepared,
            PreparedAttachment::Text {
                filename: "external.txt".into(),
                content: "selected text".into(),
            }
        );
        fs::remove_dir_all(root).unwrap();
    }
}
