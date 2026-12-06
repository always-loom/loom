//! Matching a hook's `match` value against a tool name.

/// Returns true when `pattern` matches `tool`.
///
/// The pattern is a `|`-separated list of names and globs; `*` matches any
/// sequence of characters and `?` matches one. An empty or missing pattern
/// matches every tool. Matching is case-sensitive because tool names are
/// lower-case ASCII identifiers.
pub fn matches(pattern: &str, tool: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return true;
    }
    pattern
        .split('|')
        .any(|alternative| glob_matches(alternative.trim(), tool))
}

fn glob_matches(pattern: &str, tool: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = tool.chars().collect();
    let mut pattern_index = 0;
    let mut text_index = 0;
    let mut star_pattern = None;
    let mut star_text = 0;

    while text_index < text.len() {
        if pattern_index < pattern.len() && pattern[pattern_index] == '?' {
            pattern_index += 1;
            text_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == '*' {
            star_pattern = Some(pattern_index);
            star_text = text_index;
            pattern_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == text[text_index] {
            pattern_index += 1;
            text_index += 1;
        } else if let Some(star) = star_pattern {
            pattern_index = star + 1;
            star_text += 1;
            text_index = star_text;
        } else {
            return false;
        }
    }

    pattern[pattern_index..]
        .iter()
        .all(|character| *character == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_pattern_matches_everything() {
        assert!(matches("", "write"));
        assert!(matches("   ", "write"));
    }

    #[test]
    fn matches_exact_names_and_alternatives() {
        assert!(matches("write", "write"));
        assert!(matches("write|edit", "edit"));
        assert!(!matches("write|edit", "shell"));
        assert!(matches("write | edit ", "edit"));
    }

    #[test]
    fn supports_globs() {
        assert!(matches("*", "anything"));
        assert!(matches("mcp__*__deploy", "mcp__github__deploy"));
        assert!(matches("?.rs", "a.rs"));
        assert!(!matches("?.rs", "ab.rs"));
        assert!(matches("*test*", "unit_test_runner"));
    }

    #[test]
    fn is_case_sensitive() {
        assert!(!matches("WRITE", "write"));
    }
}
