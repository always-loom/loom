//! Parse paths from paste and drag-and-drop for Unix and Windows path styles.

use std::path::PathBuf;

use crate::os::PathStyle;

/// Split and normalize paths from paste or drag-and-drop.
///
/// Paths containing spaces must be quoted or use `\ ` to avoid ambiguity
/// when multiple paths are pasted together.
pub fn resolve_dropped(input: &str, style: PathStyle) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut remaining = input.trim_start();
    while !remaining.is_empty() {
        let Some((path, rest)) = dropped_path_prefix(remaining, style) else {
            return Vec::new();
        };
        paths.push(path);
        remaining = rest.trim_start();
    }
    paths
}

/// Parse one pasted path and return the remaining input.
pub fn dropped_path_prefix(input: &str, style: PathStyle) -> Option<(PathBuf, &str)> {
    let input = input.trim_start();
    let (path, remaining) = if input.starts_with(['"', '\'']) {
        parse_quoted_path(input)?
    } else {
        parse_unquoted_path(input, char::is_whitespace)
    };
    if path.is_empty() || (!remaining.is_empty() && !remaining.starts_with(char::is_whitespace)) {
        return None;
    }
    Some((PathBuf::from(normalize_path(path, style)), remaining))
}

/// Parse a quoted path, preserving Windows separators except when escaping the quote.
pub fn parse_quoted_path(input: &str) -> Option<(String, &str)> {
    let quote = input.chars().next().filter(|ch| matches!(ch, '"' | '\''))?;
    let mut path = String::new();
    let mut slashes = 0usize;
    for (index, ch) in input.char_indices().skip(1) {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        if ch == quote {
            path.extend(std::iter::repeat_n('\\', slashes / 2));
            if slashes.is_multiple_of(2) {
                return Some((path, &input[index + quote.len_utf8()..]));
            }
        } else {
            path.extend(std::iter::repeat_n('\\', slashes));
        }
        slashes = 0;
        path.push(ch);
    }
    None
}

/// Encode a path for use inside double quotes.
pub fn quote_path(path: &str) -> String {
    let mut quoted = String::from("\"");
    for segment in path.split_inclusive('"') {
        if let Some(prefix) = segment.strip_suffix('"') {
            quoted.push_str(prefix);
            quoted.extend(std::iter::repeat_n('\\', trailing_backslashes(prefix) + 1));
            quoted.push('"');
        } else {
            quoted.push_str(segment);
        }
    }
    quoted.extend(std::iter::repeat_n('\\', trailing_backslashes(path)));
    quoted.push('"');
    quoted
}

fn trailing_backslashes(text: &str) -> usize {
    text.bytes().rev().take_while(|byte| *byte == b'\\').count()
}

pub fn parse_unquoted_path(input: &str, delimiter: impl Fn(char) -> bool) -> (String, &str) {
    let mut path = String::new();
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if delimiter(ch) {
            return (path, &input[index..]);
        }
        if ch == '\\'
            && chars
                .peek()
                .is_some_and(|(_, next)| next.is_whitespace() || matches!(next, '"' | '\''))
        {
            if let Some((_, escaped)) = chars.next() {
                path.push(escaped);
            }
        } else {
            path.push(ch);
        }
    }
    (path, "")
}

fn normalize_path(mut path: String, style: PathStyle) -> String {
    if path
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        path = decode_file_uri(&path[7..], style);
    }

    match style {
        PathStyle::Unix => path,
        PathStyle::Windows => path.replace('/', "\\"),
    }
}

fn decode_file_uri(uri_path: &str, style: PathStyle) -> String {
    let mut decoded = percent_decode(uri_path);

    if style == PathStyle::Windows {
        if let Some(path) = decoded.strip_prefix('/') {
            if is_drive_path(path) {
                return path.to_owned();
            }
        }
        if let Some(path) = decoded.strip_prefix("localhost/") {
            decoded = format!("/{path}");
            if let Some(path) = decoded.strip_prefix('/') {
                if is_drive_path(path) {
                    return path.to_owned();
                }
            }
            return decoded;
        }
        if let Some((host, path)) = decoded.split_once('/') {
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                decoded = format!(r"\\{}\{}", host, path.replace('/', "\\"));
                return decoded;
            }
        }
    } else if let Some(path) = decoded.strip_prefix("localhost/") {
        decoded = format!("/{path}");
    }

    decoded
}

fn is_drive_path(path: &str) -> bool {
    path.as_bytes().get(1) == Some(&b':')
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                decoded.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(paths: Vec<PathBuf>) -> Vec<String> {
        paths
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn parses_quoted_and_escaped_paths() {
        assert_eq!(
            strings(resolve_dropped(
                r#""/tmp/my file" /tmp/another\ file"#,
                PathStyle::Unix
            )),
            ["/tmp/my file", "/tmp/another file"]
        );
    }

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            strings(resolve_dropped("file:///tmp/my%20file", PathStyle::Unix)),
            ["/tmp/my file"]
        );
        assert_eq!(
            strings(resolve_dropped(
                "file:///C:/Users/A%20B/file.txt",
                PathStyle::Windows
            )),
            [r"C:\Users\A B\file.txt"]
        );
    }

    #[test]
    fn preserves_windows_drive_and_unc_paths() {
        assert_eq!(
            strings(resolve_dropped(
                r#""C:\Users\A B\file.txt" \\server\share\file.txt"#,
                PathStyle::Windows
            )),
            [r"C:\Users\A B\file.txt", r"\\server\share\file.txt"]
        );
    }

    #[test]
    fn converts_remote_file_uri_to_unc_path() {
        assert_eq!(
            strings(resolve_dropped(
                "file://server/share/a%20b",
                PathStyle::Windows
            )),
            [r"\\server\share\a b"]
        );
    }
}
