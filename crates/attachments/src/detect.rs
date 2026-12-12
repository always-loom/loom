//! Classify supported attachments from their file extensions.

use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttachmentKind {
    Image { mime: &'static str },
    Pdf,
    Word,
    Spreadsheet,
    Csv,
    Text,
    Unsupported,
}

pub fn detect(path: &Path) -> AttachmentKind {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => AttachmentKind::Image { mime: "image/png" },
        "jpg" | "jpeg" => AttachmentKind::Image { mime: "image/jpeg" },
        "webp" => AttachmentKind::Image { mime: "image/webp" },
        "gif" => AttachmentKind::Image { mime: "image/gif" },
        "bmp" => AttachmentKind::Image { mime: "image/bmp" },
        "pdf" => AttachmentKind::Pdf,
        "docx" => AttachmentKind::Word,
        "xlsx" | "xls" | "xlsb" | "ods" => AttachmentKind::Spreadsheet,
        "csv" => AttachmentKind::Csv,
        "txt" | "md" | "rs" | "toml" | "json" | "yaml" | "yml" | "xml" | "html" | "css" | "js"
        | "ts" | "py" | "sh" | "log" | "ini" | "conf" | "sql" | "go" | "java" | "c" | "h"
        | "cpp" | "cs" | "rb" | "php" | "swift" | "kt" => AttachmentKind::Text,
        _ => AttachmentKind::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_types_case_insensitively() {
        assert_eq!(
            detect(Path::new("photo.JPEG")),
            AttachmentKind::Image { mime: "image/jpeg" }
        );
        assert_eq!(detect(Path::new("report.PDF")), AttachmentKind::Pdf);
        assert_eq!(
            detect(Path::new("budget.xlsx")),
            AttachmentKind::Spreadsheet
        );
        assert_eq!(
            detect(Path::new("archive.bin")),
            AttachmentKind::Unsupported
        );
        assert_eq!(
            detect(Path::new("design.customext")),
            AttachmentKind::Unsupported
        );
    }
}
