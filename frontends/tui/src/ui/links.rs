//! Clickable link, file path, and slash-command detection for the TUI.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use unicode_width::UnicodeWidthStr;

use crate::selection::TextPosition;

/// Target opened or executed when a user clicks a detected region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Url(String),
    FilePath {
        raw: String,
        path: String,
        line: Option<usize>,
    },
    Command(String),
}

/// A clickable span within rendered transcript lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClickableRegion {
    pub line: usize,
    /// Inclusive column offset in display width.
    pub col_start: usize,
    /// Exclusive column offset in display width.
    pub col_end: usize,
    pub target: LinkTarget,
}

const ALLOWED_COMMANDS: &[&str] = &[
    "help",
    "mode",
    "doctor",
    "tools",
    "models",
    "model",
    "provider",
    "permissions",
    "attachments",
    "sessions",
    "resume",
    "context",
    "cost",
    "usage",
    "diff",
    "mcp",
    "plugins",
    "memory",
    "commands",
    "clear",
];

const LEADING_TRIM: &[char] = &['(', '[', '{', '<', '"', '\'', '`'];
const TRAILING_TRIM: &[char] = &[
    '.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '"', '\'', '`',
];

/// Returns `true` only for well-formed `http://` or `https://` URLs with a
/// non-empty host and no whitespace or control characters.
pub fn is_safe_url(url: &str) -> bool {
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }

    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    let Some(rest) = rest else {
        return false;
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return false;
    }

    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        match bracketed.split_once(']') {
            Some((ipv6, _)) => ipv6,
            None => return false,
        }
    } else {
        host_port.split(':').next().unwrap_or("")
    };

    !host.is_empty()
}

/// Formats an OSC 8 terminal hyperlink escape sequence for safe URLs and
/// control-free labels.
#[cfg(test)]
pub fn osc8_hyperlink(url: &str, label: &str) -> Option<String> {
    if !is_safe_url(url) || label.chars().any(char::is_control) {
        return None;
    }
    Some(format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\"))
}

/// Validates a URL with [`is_safe_url`] and opens it using the platform opener
/// without shell interpolation.
pub fn open_url_safely(url: &str) -> Result<(), String> {
    if !is_safe_url(url) {
        return Err("refusing to open unsafe URL".to_string());
    }

    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };

    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        return Err("opening URLs is not supported on this platform".to_string());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("failed to open URL: {err}"))
    }
}

/// Validates that a raw path (with optional `:line` suffix) resolves inside
/// either the active `workspace` or `<home>/.nonius`.
pub fn validate_safe_path(
    raw: &str,
    workspace: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }

    let (path_str, _) = split_path_and_line(raw);
    if path_str.is_empty() || path_str == "~" {
        return None;
    }

    if let Some(rest) = path_str.strip_prefix("~/") {
        let home_dir = home?;
        let allowed_root = normalize_path(&home_dir.join(".nonius"))?;
        let candidate = normalize_path(&home_dir.join(rest))?;
        return enforce_root(&candidate, &allowed_root);
    }

    let workspace_dir = workspace?;
    let allowed_root = normalize_path(workspace_dir)?;
    let raw_path = Path::new(path_str);
    let joined = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        workspace_dir.join(raw_path)
    };
    let candidate = normalize_path(&joined)?;
    enforce_root(&candidate, &allowed_root)
}

/// Extracts clickable URL, file-path, and built-in slash-command regions from
/// rendered lines.
pub fn extract_regions_from_lines(lines: &[String]) -> Vec<ClickableRegion> {
    let mut regions = Vec::new();

    for (line_idx, line) in lines.iter().enumerate() {
        let mut cursor = 0;
        while cursor < line.len() {
            let rest = &line[cursor..];
            let Some(ws_rel) = rest.find(|c: char| !c.is_whitespace()) else {
                break;
            };
            let tok_start = cursor + ws_rel;
            let tok_rest = &line[tok_start..];
            let tok_len = tok_rest.find(char::is_whitespace).unwrap_or(tok_rest.len());
            let tok_end = tok_start + tok_len;
            cursor = tok_end;

            let raw_tok = &line[tok_start..tok_end];
            let trimmed_start_str = raw_tok.trim_start_matches(LEADING_TRIM);
            let leading_trimmed = raw_tok.len() - trimmed_start_str.len();
            let candidate = trimmed_start_str.trim_end_matches(TRAILING_TRIM);
            if candidate.is_empty() {
                continue;
            }

            let cand_byte_start = tok_start + leading_trimmed;
            let cand_byte_end = cand_byte_start + candidate.len();

            let target = if let Some(url) = extract_url(candidate) {
                Some(LinkTarget::Url(url))
            } else if let Some(cmd) = extract_command(candidate) {
                Some(LinkTarget::Command(cmd))
            } else {
                extract_file_path(candidate)
            };

            if let Some(target) = target {
                let col_start = line[..cand_byte_start].width();
                let col_end = line[..cand_byte_end].width();
                if col_end > col_start {
                    regions.push(ClickableRegion {
                        line: line_idx,
                        col_start,
                        col_end,
                        target,
                    });
                }
            }
        }
    }

    regions
}

/// Returns the target of the first region containing `position`.
pub fn hit_test(regions: &[ClickableRegion], position: TextPosition) -> Option<&LinkTarget> {
    regions
        .iter()
        .find(|region| {
            region.line == position.line
                && position.column >= region.col_start
                && position.column < region.col_end
        })
        .map(|region| &region.target)
}

fn extract_url(candidate: &str) -> Option<String> {
    if (candidate.starts_with("http://") || candidate.starts_with("https://"))
        && is_safe_url(candidate)
    {
        Some(candidate.to_string())
    } else {
        None
    }
}

fn extract_command(candidate: &str) -> Option<String> {
    let name = candidate.strip_prefix('/')?;
    if ALLOWED_COMMANDS.contains(&name) {
        Some(format!("/{name}"))
    } else {
        None
    }
}

fn extract_file_path(candidate: &str) -> Option<LinkTarget> {
    if candidate.contains("://")
        || candidate.starts_with("//")
        || candidate.starts_with("mailto:")
        || candidate.starts_with("javascript:")
        || candidate.starts_with("data:")
        || candidate.starts_with("file:")
    {
        return None;
    }

    // Exclude email addresses (e.g. user@example.com or user@host/foo).
    if candidate.contains('@') {
        return None;
    }

    let (path_part, line_num) = split_path_and_line(candidate);
    if path_part.is_empty() || !path_part.contains('/') {
        return None;
    }

    let last_segment = path_part.rsplit('/').next().unwrap_or("");
    if last_segment.is_empty() {
        return None;
    }

    let looks_like_path = path_part.starts_with("~/")
        || path_part.starts_with("./")
        || path_part.starts_with("../")
        || line_num.is_some()
        || last_segment.contains('.')
        || path_part.matches('/').count() >= 2;

    if !looks_like_path {
        return None;
    }

    Some(LinkTarget::FilePath {
        raw: candidate.to_string(),
        path: path_part.to_string(),
        line: line_num,
    })
}

fn split_path_and_line(raw: &str) -> (&str, Option<usize>) {
    if let Some((prefix, suffix)) = raw.rsplit_once(':') {
        if !prefix.is_empty() && !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(line_num) = suffix.parse::<usize>() {
                return (prefix, Some(line_num));
            }
        }
    }
    (raw, None)
}

fn normalize_path(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Some(normalized)
}

fn enforce_root(candidate: &Path, allowed_root: &Path) -> Option<PathBuf> {
    if !candidate.starts_with(allowed_root) {
        return None;
    }

    if candidate.exists() && allowed_root.exists() {
        let canon_candidate = std::fs::canonicalize(candidate).ok()?;
        let canon_root = std::fs::canonicalize(allowed_root).ok()?;
        if !canon_candidate.starts_with(&canon_root) {
            return None;
        }
        return Some(canon_candidate);
    }

    Some(candidate.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_safe_url_accepts_http_and_https_only() {
        assert!(is_safe_url("https://example.com"));
        assert!(is_safe_url("http://example.com/path?a=1#frag"));
        assert!(is_safe_url("http://localhost:8080/health"));
        assert!(is_safe_url("http://[::1]:3000/"));

        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("file:///etc/passwd"));
        assert!(!is_safe_url("data:text/html,<script>alert(1)</script>"));
        assert!(!is_safe_url("ftp://example.com/file"));
        assert!(!is_safe_url("https://"));
        assert!(!is_safe_url("https:///no-host"));
        assert!(!is_safe_url("https://example.com/has space"));
        assert!(!is_safe_url("https://example.com/\x1b]8;;"));
        assert!(!is_safe_url("https://example.com/\x7f"));
        assert!(!is_safe_url("https://example.com/\n"));
    }

    #[test]
    fn osc8_hyperlink_guards_url_and_label() {
        let ok = osc8_hyperlink("https://example.com/docs", "Docs");
        assert_eq!(
            ok.as_deref(),
            Some("\x1b]8;;https://example.com/docs\x1b\\Docs\x1b]8;;\x1b\\")
        );

        assert_eq!(osc8_hyperlink("javascript:alert(1)", "click"), None);
        assert_eq!(osc8_hyperlink("https://example.com", "bad\x1blabel"), None);
        assert_eq!(osc8_hyperlink("https://example.com", "bad\nlabel"), None);
    }

    #[test]
    fn validate_safe_path_enforces_workspace_and_nonius_home() {
        let ws = Path::new("/tmp/nonius-workspace");
        let home = Path::new("/tmp/nonius-home");

        assert_eq!(
            validate_safe_path("src/main.rs", Some(ws), Some(home)),
            Some(ws.join("src/main.rs"))
        );
        assert_eq!(
            validate_safe_path("frontends/tui/src/app.rs:42", Some(ws), Some(home)),
            Some(ws.join("frontends/tui/src/app.rs"))
        );
        assert_eq!(
            validate_safe_path("~/.nonius/config.toml", Some(ws), Some(home)),
            Some(home.join(".nonius/config.toml"))
        );

        assert_eq!(
            validate_safe_path("../../etc/passwd", Some(ws), Some(home)),
            None
        );
        assert_eq!(
            validate_safe_path("~/.nonius/../../etc/passwd", Some(ws), Some(home)),
            None
        );
        assert_eq!(validate_safe_path("~/secret", Some(ws), Some(home)), None);
        assert_eq!(
            validate_safe_path("src/main.rs\x00", Some(ws), Some(home)),
            None
        );
    }

    #[test]
    fn extract_regions_from_lines_detects_urls_paths_and_commands() {
        let lines = vec![
            "Docs: https://example.com/guide, and http://localhost:8080/.".to_string(),
            "Edit src/main.rs or frontends/tui/src/app.rs:42 and ~/.nonius/config.toml".to_string(),
            "Run /doctor or /help; ignore /unknown and user@example.com".to_string(),
        ];

        let regions = extract_regions_from_lines(&lines);

        assert!(regions.iter().any(|r| {
            r.line == 0
                && r.target == LinkTarget::Url("https://example.com/guide".to_string())
                && &lines[0][r.col_start..r.col_end] == "https://example.com/guide"
        }));
        assert!(regions.iter().any(|r| {
            r.line == 0
                && r.target == LinkTarget::Url("http://localhost:8080/".to_string())
                && &lines[0][r.col_start..r.col_end] == "http://localhost:8080/"
        }));
        assert!(regions.iter().any(|r| {
            r.line == 1
                && r.target
                    == LinkTarget::FilePath {
                        raw: "src/main.rs".to_string(),
                        path: "src/main.rs".to_string(),
                        line: None,
                    }
        }));
        assert!(regions.iter().any(|r| {
            r.line == 1
                && r.target
                    == LinkTarget::FilePath {
                        raw: "frontends/tui/src/app.rs:42".to_string(),
                        path: "frontends/tui/src/app.rs".to_string(),
                        line: Some(42),
                    }
        }));
        assert!(regions.iter().any(|r| {
            r.line == 1
                && r.target
                    == LinkTarget::FilePath {
                        raw: "~/.nonius/config.toml".to_string(),
                        path: "~/.nonius/config.toml".to_string(),
                        line: None,
                    }
        }));
        assert!(regions
            .iter()
            .any(|r| { r.line == 2 && r.target == LinkTarget::Command("/doctor".to_string()) }));
        assert!(regions
            .iter()
            .any(|r| { r.line == 2 && r.target == LinkTarget::Command("/help".to_string()) }));
        assert!(!regions
            .iter()
            .any(|r| r.target == LinkTarget::Command("/unknown".to_string())));
        assert!(!regions.iter().any(|r| match &r.target {
            LinkTarget::FilePath { raw, .. } => raw.contains('@'),
            _ => false,
        }));
    }

    #[test]
    fn hit_test_handles_scrolled_lines_and_exact_boundaries() {
        let regions = vec![ClickableRegion {
            line: 7,
            col_start: 5,
            col_end: 12,
            target: LinkTarget::Command("/doctor".to_string()),
        }];

        assert_eq!(
            hit_test(&regions, TextPosition { line: 7, column: 4 }),
            None
        );
        assert_eq!(
            hit_test(&regions, TextPosition { line: 7, column: 5 }),
            Some(&LinkTarget::Command("/doctor".to_string()))
        );
        assert_eq!(
            hit_test(
                &regions,
                TextPosition {
                    line: 7,
                    column: 11
                }
            ),
            Some(&LinkTarget::Command("/doctor".to_string()))
        );
        assert_eq!(
            hit_test(
                &regions,
                TextPosition {
                    line: 7,
                    column: 12
                }
            ),
            None
        );
        assert_eq!(
            hit_test(&regions, TextPosition { line: 0, column: 5 }),
            None
        );
    }
}
