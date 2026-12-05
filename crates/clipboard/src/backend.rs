//! Native clipboard access and a testable copy fallback chain.

use std::io::Write;
use std::path::PathBuf;

use crate::osc52::write_osc52;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub trait ClipboardBackend {
    fn copy_text(&mut self, text: &str) -> Result<(), String>;
    fn paste_files(&mut self) -> Result<Vec<PathBuf>, String>;
    fn paste_text(&mut self) -> Result<String, String>;
    fn paste_image(&mut self) -> Result<ClipboardImage, String>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipboardContent {
    Files(Vec<PathBuf>),
    Image(ClipboardImage),
    Text(String),
}

pub fn paste_with_fallback(
    backend: &mut impl ClipboardBackend,
) -> Result<ClipboardContent, String> {
    let files = backend.paste_files();
    if let Ok(files) = &files {
        if !files.is_empty() {
            return Ok(ClipboardContent::Files(files.clone()));
        }
    }

    let image_error = match backend.paste_image() {
        Ok(image) => return Ok(ClipboardContent::Image(image)),
        Err(error) => error,
    };
    let text_error = match backend.paste_text() {
        Ok(text) => return Ok(ClipboardContent::Text(text)),
        Err(error) => error,
    };

    Err(format!(
        "files: {}; image: {}; text: {}",
        files
            .err()
            .unwrap_or_else(|| "no files on clipboard".into()),
        image_error,
        text_error
    ))
}

#[derive(Default)]
pub struct NativeClipboard {
    clipboard: Option<arboard::Clipboard>,
    unavailable: Option<String>,
}

impl NativeClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_available(&mut self) -> Result<(), String> {
        self.clipboard().map(|_| ())
    }

    fn clipboard(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.clipboard.is_none() && self.unavailable.is_none() {
            match arboard::Clipboard::new() {
                Ok(clipboard) => self.clipboard = Some(clipboard),
                Err(error) => self.unavailable = Some(error.to_string()),
            }
        }

        self.clipboard.as_mut().ok_or_else(|| {
            self.unavailable
                .clone()
                .unwrap_or_else(|| "native clipboard is unavailable".into())
        })
    }
}

impl ClipboardBackend for NativeClipboard {
    fn copy_text(&mut self, text: &str) -> Result<(), String> {
        self.clipboard()?
            .set_text(text.to_owned())
            .map_err(|error| error.to_string())
    }

    fn paste_text(&mut self) -> Result<String, String> {
        self.clipboard()?
            .get_text()
            .map_err(|error| error.to_string())
    }

    fn paste_files(&mut self) -> Result<Vec<PathBuf>, String> {
        self.clipboard()?
            .get()
            .file_list()
            .map_err(|error| error.to_string())
    }

    fn paste_image(&mut self) -> Result<ClipboardImage, String> {
        let image = self
            .clipboard()?
            .get_image()
            .map_err(|error| error.to_string())?;
        Ok(ClipboardImage {
            width: image
                .width
                .try_into()
                .map_err(|_| "image width is too large")?,
            height: image
                .height
                .try_into()
                .map_err(|_| "image height is too large")?,
            rgba: image.bytes.into_owned(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CopyMethod {
    Native,
    Osc52 { truncated: bool },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CopyOutcome {
    pub method: Option<CopyMethod>,
    pub message: String,
}

pub fn copy_with_fallback(
    backend: &mut impl ClipboardBackend,
    osc52_allowed: bool,
    output: &mut impl Write,
    text: &str,
    tmux_passthrough: bool,
) -> CopyOutcome {
    match backend.copy_text(text) {
        Ok(()) => CopyOutcome {
            method: Some(CopyMethod::Native),
            message: "Copied via native clipboard.".into(),
        },
        Err(native_error) if osc52_allowed => {
            match write_osc52(output, text, tmux_passthrough) {
            Ok(truncated) => CopyOutcome {
                method: Some(CopyMethod::Osc52 { truncated }),
                message: if truncated {
                    "Copied via OSC 52; the clipboard text was truncated.".into()
                } else {
                    "Copied via OSC 52.".into()
                },
            },
            Err(error) => CopyOutcome {
                method: None,
                message: format!(
                    "Clipboard copy failed (native: {native_error}; OSC 52: {error}). Use /save-copy to save the response in the workspace."
                ),
            },
            }
        }
        Err(error) => CopyOutcome {
            method: None,
            message: format!(
                "Clipboard unavailable: {error}. Use /save-copy to save the response in the workspace."
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeClipboard {
        copy_error: Option<String>,
        files: Vec<PathBuf>,
        image: Option<ClipboardImage>,
        text: Option<String>,
        reads: Vec<&'static str>,
    }

    impl ClipboardBackend for FakeClipboard {
        fn copy_text(&mut self, _: &str) -> Result<(), String> {
            self.copy_error.clone().map_or(Ok(()), Err)
        }

        fn paste_text(&mut self) -> Result<String, String> {
            self.reads.push("text");
            self.text
                .clone()
                .ok_or_else(|| "no text on clipboard".into())
        }

        fn paste_files(&mut self) -> Result<Vec<PathBuf>, String> {
            self.reads.push("files");
            if self.files.is_empty() {
                Err("no files on clipboard".into())
            } else {
                Ok(self.files.clone())
            }
        }

        fn paste_image(&mut self) -> Result<ClipboardImage, String> {
            self.reads.push("image");
            self.image
                .clone()
                .ok_or_else(|| "no image on clipboard".into())
        }
    }

    #[test]
    fn copy_prefers_native_and_uses_osc52_only_when_allowed() {
        let mut output = Vec::new();
        let native = copy_with_fallback(
            &mut FakeClipboard::default(),
            true,
            &mut output,
            "hello",
            false,
        );
        assert_eq!(native.method, Some(CopyMethod::Native));
        assert!(output.is_empty());

        let mut clipboard = FakeClipboard {
            copy_error: Some("headless".into()),
            ..FakeClipboard::default()
        };
        let fallback = copy_with_fallback(&mut clipboard, true, &mut output, "hello", false);
        assert_eq!(
            fallback.method,
            Some(CopyMethod::Osc52 { truncated: false })
        );
        assert!(String::from_utf8(output).unwrap().contains("]52;c;"));
    }

    #[test]
    fn copy_reports_native_failure_when_osc52_is_not_allowed() {
        let mut clipboard = FakeClipboard {
            copy_error: Some("headless".into()),
            ..FakeClipboard::default()
        };
        let outcome = copy_with_fallback(&mut clipboard, false, &mut Vec::new(), "hello", false);
        assert_eq!(outcome.method, None);
        assert!(outcome.message.contains("headless"));
    }

    #[test]
    fn paste_tries_files_then_image_then_text() {
        let image = ClipboardImage {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
        let mut clipboard = FakeClipboard {
            image: Some(image.clone()),
            text: Some("text".into()),
            ..FakeClipboard::default()
        };
        assert_eq!(
            paste_with_fallback(&mut clipboard).unwrap(),
            ClipboardContent::Image(image)
        );
        assert_eq!(clipboard.reads, ["files", "image"]);

        clipboard.reads.clear();
        clipboard.image = None;
        clipboard.files = vec![PathBuf::from("a.txt")];
        assert_eq!(
            paste_with_fallback(&mut clipboard).unwrap(),
            ClipboardContent::Files(vec![PathBuf::from("a.txt")])
        );
        assert_eq!(clipboard.reads, ["files"]);

        clipboard.reads.clear();
        clipboard.files.clear();
        assert_eq!(
            paste_with_fallback(&mut clipboard).unwrap(),
            ClipboardContent::Text("text".into())
        );
        assert_eq!(clipboard.reads, ["files", "image", "text"]);
    }
}
