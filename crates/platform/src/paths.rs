//! Parsing path dari paste dan drag-drop untuk gaya path Unix maupun Windows.

use std::path::PathBuf;

use crate::os::PathStyle;

/// Memecah dan menormalkan path hasil paste/drag-drop.
///
/// Path yang mengandung spasi harus dikutip atau memakai `\ ` agar tidak ambigu
/// dengan beberapa path yang dipaste sekaligus.
pub fn resolve_dropped(input: &str, style: PathStyle) -> Vec<PathBuf> {
    tokenize(input)
        .into_iter()
        .map(|token| normalize_path(token, style))
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut characters = input.chars().peekable();

    while let Some(character) = characters.next() {
        if character == '\\'
            && characters
                .peek()
                .is_some_and(|next| next.is_whitespace() || *next == '"' || *next == '\'')
        {
            if let Some(escaped) = characters.next() {
                current.push(escaped);
            }
            continue;
        }

        if let Some(active_quote) = quote {
            if character == active_quote {
                quote = None;
            } else {
                current.push(character);
            }
        } else if character == '"' || character == '\'' {
            quote = Some(character);
        } else if character.is_whitespace() {
            push_token(&mut tokens, &mut current);
        } else {
            current.push(character);
        }
    }
    push_token(&mut tokens, &mut current);
    tokens
}

fn push_token(tokens: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        tokens.push(std::mem::take(current));
    }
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
