//! Render a small, safe Markdown subset as styled terminal text.

use crate::theme::Theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

pub fn render_markdown(source: &str, base: Style, theme: &Theme) -> Vec<Line<'static>> {
    let mut rendered = Vec::new();
    let mut in_code_block = false;

    for source_line in source.split('\n') {
        let trimmed = source_line.trim_start();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }

        if in_code_block {
            rendered.push(Line::from(Span::styled(source_line.to_owned(), theme.code)));
            continue;
        }

        if let Some((heading_level, content)) = heading_content(trimmed) {
            let style = if heading_level == 1 {
                theme.heading
            } else {
                theme.heading.add_modifier(Modifier::UNDERLINED)
            };
            rendered.push(Line::from(inline_spans(content, style, theme)));
        } else if let Some(content) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let mut spans = vec![Span::styled("• ", theme.muted)];
            spans.extend(inline_spans(content, base, theme));
            rendered.push(Line::from(spans));
        } else if let Some(content) = trimmed.strip_prefix("> ") {
            rendered.push(Line::from(inline_spans(content, theme.muted, theme)));
        } else {
            rendered.push(Line::from(inline_spans(source_line, base, theme)));
        }
    }

    rendered
}

fn heading_content(line: &str) -> Option<(usize, &str)> {
    let level = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&level) && line.as_bytes().get(level) == Some(&b' ') {
        Some((level, &line[level + 1..]))
    } else {
        None
    }
}

fn inline_spans(line: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut cursor = 0;

    while cursor < line.len() {
        let remaining = &line[cursor..];
        let marker = if remaining.starts_with("**") {
            Some("**")
        } else if remaining.starts_with('`') || remaining.starts_with('*') {
            remaining.get(..1)
        } else {
            None
        };

        if let Some(marker) = marker {
            let content_start = cursor + marker.len();
            if let Some(relative_end) = line[content_start..].find(marker) {
                if !plain.is_empty() {
                    append_text_spans(&mut spans, &plain, base, theme);
                    plain.clear();
                }
                let content_end = content_start + relative_end;
                let content = &line[content_start..content_end];
                match marker {
                    "`" => append_text_spans(&mut spans, content, theme.code, theme),
                    "**" => append_text_spans(
                        &mut spans,
                        content,
                        base.add_modifier(Modifier::BOLD),
                        theme,
                    ),
                    _ => append_text_spans(
                        &mut spans,
                        content,
                        base.add_modifier(Modifier::ITALIC),
                        theme,
                    ),
                }
                cursor = content_end + marker.len();
                continue;
            }
        }

        // The cursor advances only by ASCII markers or complete UTF-8 characters.
        let character = remaining
            .chars()
            .next()
            .expect("cursor always points to a character boundary");
        plain.push(character);
        cursor += character.len_utf8();
    }

    if !plain.is_empty() {
        append_text_spans(&mut spans, &plain, base, theme);
    }
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

fn append_text_spans(spans: &mut Vec<Span<'static>>, text: &str, base: Style, theme: &Theme) {
    for segment in text.split_inclusive(char::is_whitespace) {
        let word_end = segment.find(char::is_whitespace).unwrap_or(segment.len());
        let (word, whitespace) = segment.split_at(word_end);
        let prefix_len = word.len() - word.trim_start_matches(is_path_prefix_punctuation).len();
        let (prefix, candidate) = word.split_at(prefix_len);
        let path_len = candidate.trim_end_matches(is_path_suffix_punctuation).len();
        let (path, suffix) = candidate.split_at(path_len);

        if !prefix.is_empty() {
            spans.push(Span::styled(prefix.to_owned(), base));
        }
        if let Some(style) = path_style(path, theme) {
            spans.push(Span::styled(path.to_owned(), style));
        } else if !path.is_empty() {
            spans.push(Span::styled(path.to_owned(), base));
        }
        if !suffix.is_empty() {
            spans.push(Span::styled(suffix.to_owned(), base));
        }
        if !whitespace.is_empty() {
            spans.push(Span::styled(whitespace.to_owned(), base));
        }
    }
}

fn path_style(token: &str, theme: &Theme) -> Option<Style> {
    if token.is_empty() || token.contains("://") {
        return None;
    }
    if token.starts_with('@') && token.len() > 1 {
        return Some(theme.attachment);
    }
    if token.contains('@') {
        return None;
    }
    if matches!(token, "." | "..") || token.ends_with('/') || token.ends_with('\\') {
        return Some(theme.path_directory);
    }

    let has_separator = token.contains('/') || token.contains('\\');
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let has_extension = name
        .strip_prefix('.')
        .filter(|name| !name.contains('.'))
        .is_some()
        || name
            .rsplit_once('.')
            .is_some_and(|(base, extension)| !base.is_empty() && !extension.is_empty());
    if has_extension {
        Some(theme.path_file)
    } else if has_separator {
        Some(theme.path_directory)
    } else {
        None
    }
}

fn is_path_prefix_punctuation(character: char) -> bool {
    matches!(character, '(' | '[' | '{' | '<' | '"' | '\'')
}

fn is_path_suffix_punctuation(character: char) -> bool {
    matches!(
        character,
        ')' | ']' | '}' | '>' | '"' | '\'' | ',' | '.' | ':' | ';' | '!' | '?'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn renders_headings_lists_and_inline_emphasis() {
        let theme = Theme::default();
        let lines = render_markdown("# Heading\n- **bold** and `code`", theme.assistant, &theme);

        assert_eq!(lines[0].spans[0].content, "Heading");
        assert_eq!(lines[1].spans[0].content, "• ");
        assert!(lines[1].spans.iter().any(|span| {
            span.content == "bold" && span.style.add_modifier.contains(Modifier::BOLD)
        }));
        assert!(lines[1]
            .spans
            .iter()
            .any(|span| span.content == "code" && span.style.fg == Some(Color::Gray)));
    }

    #[test]
    fn renders_fenced_code_without_markers() {
        let theme = Theme::default();
        let lines = render_markdown("```rust\nlet answer = 42;\n```", theme.assistant, &theme);

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans[0].content, "let answer = 42;");
        assert_eq!(lines[0].spans[0].style, theme.code);
    }

    #[test]
    fn styles_directory_and_file_paths() {
        let theme = Theme::default();
        let lines = render_markdown(
            "Open crates/agent, then edit `src/main.rs`.",
            theme.assistant,
            &theme,
        );

        assert!(lines[0]
            .spans
            .iter()
            .any(|span| span.content == "crates/agent" && span.style == theme.path_directory));
        assert!(lines[0]
            .spans
            .iter()
            .any(|span| { span.content == "src/main.rs" && span.style == theme.path_file }));
    }

    #[test]
    fn styles_file_mentions_as_attachments() {
        let theme = Theme::default();
        let lines = render_markdown(
            "Please inspect @image-1.png and @notes.custom",
            theme.user,
            &theme,
        );

        for mention in ["@image-1.png", "@notes.custom"] {
            assert!(lines[0]
                .spans
                .iter()
                .any(|span| span.content == mention && span.style == theme.attachment));
        }
        assert!(lines[0]
            .spans
            .iter()
            .any(|span| span.content == "Please" && span.style == theme.user));
    }
}
