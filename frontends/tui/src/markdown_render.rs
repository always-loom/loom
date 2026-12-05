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
                    spans.push(Span::styled(std::mem::take(&mut plain), base));
                }
                let content_end = content_start + relative_end;
                let content = &line[content_start..content_end];
                let style = match marker {
                    "`" => theme.code,
                    "**" => base.add_modifier(Modifier::BOLD),
                    _ => base.add_modifier(Modifier::ITALIC),
                };
                spans.push(Span::styled(content.to_owned(), style));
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
        spans.push(Span::styled(plain, base));
    }
    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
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
            .any(|span| span.content == "code" && span.style.fg == Some(Color::LightYellow)));
    }

    #[test]
    fn renders_fenced_code_without_markers() {
        let theme = Theme::default();
        let lines = render_markdown("```rust\nlet answer = 42;\n```", theme.assistant, &theme);

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans[0].content, "let answer = 42;");
        assert_eq!(lines[0].spans[0].style, theme.code);
    }
}
