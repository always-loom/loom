//! Rich colored Markdown renderer and status badges for terminal output.

use crate::theme::Theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

const INLINE_CODE_BG: Color = Color::Rgb(38, 44, 54);
const CODE_BLOCK_BG: Color = Color::Rgb(28, 33, 42);
const CODE_BLOCK_FG: Color = Color::Rgb(215, 222, 232);

/// Render a styled pill/prefix badge for message roles and runtime states.
pub fn status_badge(label: &str, theme: &Theme) -> Span<'static> {
    let style = match label {
        "Info" => Style::default()
            .fg(Color::Cyan)
            .bg(Color::Rgb(30, 58, 95))
            .add_modifier(Modifier::BOLD),
        "Warn" => Style::default()
            .fg(Color::Yellow)
            .bg(Color::Rgb(66, 52, 16))
            .add_modifier(Modifier::BOLD),
        "Error" => Style::default()
            .fg(Color::LightRed)
            .bg(Color::Rgb(68, 24, 24))
            .add_modifier(Modifier::BOLD),
        "OK" => Style::default()
            .fg(Color::LightGreen)
            .bg(Color::Rgb(20, 58, 36))
            .add_modifier(Modifier::BOLD),
        "Running" => Style::default()
            .fg(Color::LightCyan)
            .bg(Color::Rgb(20, 54, 72))
            .add_modifier(Modifier::BOLD),
        "You" => theme.user,
        "Nonius" => Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
        _ => theme.muted,
    };
    Span::styled(label.to_owned(), style)
}

/// Render Markdown into styled `ratatui` lines.
///
/// Safe for streaming input: unclosed fences, emphasis, or inline code spans
/// never panic or drop content.
pub fn render_markdown(source: &str, base: Style, theme: &Theme) -> Vec<Line<'static>> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut rendered = Vec::new();
    let mut in_code_block = false;
    let mut index = 0;

    let code_block_style = Style::default().fg(CODE_BLOCK_FG).bg(CODE_BLOCK_BG);
    let code_border_style = theme.muted;
    let code_lang_style = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);

    while index < lines.len() {
        let source_line = lines[index];
        let trimmed = source_line.trim_start();

        if let Some(after_fence) = trimmed.strip_prefix("```") {
            if !in_code_block {
                in_code_block = true;
                let lang = after_fence.trim();
                let mut header = vec![Span::styled("╭─", code_border_style)];
                if !lang.is_empty() {
                    header.push(Span::styled(" ", code_border_style));
                    header.push(Span::styled(lang.to_owned(), code_lang_style));
                }
                rendered.push(Line::from(header));
            } else {
                in_code_block = false;
                rendered.push(Line::from(Span::styled("╰─", code_border_style)));
            }
            index += 1;
            continue;
        }

        if in_code_block {
            rendered.push(Line::from(vec![
                Span::styled("│ ", code_border_style),
                Span::styled(source_line.to_owned(), code_block_style),
            ]));
            index += 1;
            continue;
        }

        if is_table_row(trimmed)
            && index + 1 < lines.len()
            && is_table_separator_row(lines[index + 1].trim_start())
        {
            let header_cells = parse_table_row(trimmed);
            let mut body_rows = Vec::new();
            index += 2;
            while index < lines.len() && is_table_row(lines[index].trim_start()) {
                body_rows.push(parse_table_row(lines[index].trim_start()));
                index += 1;
            }
            rendered.extend(render_table(&header_cells, &body_rows, base, theme));
            continue;
        }

        if let Some((heading_level, content)) = heading_content(trimmed) {
            let style = match heading_level {
                1 => Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
                2 => Style::default()
                    .fg(Color::LightBlue)
                    .add_modifier(Modifier::BOLD),
                _ => Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            };
            rendered.push(Line::from(inline_spans(content, style, theme)));
        } else if let Some(content) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let bullet_style = Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD);
            let mut spans = vec![Span::styled("• ", bullet_style)];
            spans.extend(inline_spans(content, base, theme));
            rendered.push(Line::from(spans));
        } else if let Some((marker, content)) = ordered_list_content(trimmed) {
            let marker_style = Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD);
            let mut spans = vec![Span::styled(marker.to_owned(), marker_style)];
            spans.extend(inline_spans(content, base, theme));
            rendered.push(Line::from(spans));
        } else if let Some(content) = trimmed.strip_prefix("> ") {
            let mut spans = vec![Span::styled("│ ", theme.muted)];
            spans.extend(inline_spans(content, theme.muted, theme));
            rendered.push(Line::from(spans));
        } else {
            rendered.push(Line::from(inline_spans(source_line, base, theme)));
        }

        index += 1;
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

fn ordered_list_content(line: &str) -> Option<(&str, &str)> {
    let digits_len = line
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits_len == 0 {
        return None;
    }
    let rest = &line[digits_len..];
    if rest.starts_with(". ") {
        let marker_end = digits_len + 2;
        Some((&line[..marker_end], &line[marker_end..]))
    } else {
        None
    }
}

fn is_table_row(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|') && trimmed.len() > 1 && trimmed[1..].contains('|')
}

fn is_table_separator_row(line: &str) -> bool {
    if !is_table_row(line) {
        return false;
    }
    let cells = parse_table_row(line);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim();
            !cell.is_empty()
                && cell
                    .chars()
                    .all(|character| matches!(character, '-' | ':' | ' '))
                && cell.contains('-')
        })
}

fn parse_table_row(line: &str) -> Vec<&str> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(str::trim).collect()
}

fn render_table(
    header: &[&str],
    body: &[Vec<&str>],
    base: Style,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let col_count = std::iter::once(header.len())
        .chain(body.iter().map(Vec::len))
        .max()
        .unwrap_or(0);

    let mut widths = vec![0usize; col_count];
    for (col, cell) in header.iter().enumerate() {
        widths[col] = widths[col].max(UnicodeWidthStr::width(*cell));
    }
    for row in body {
        for (col, cell) in row.iter().enumerate() {
            widths[col] = widths[col].max(UnicodeWidthStr::width(*cell));
        }
    }

    let separator_style = theme.muted;
    let header_style = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);

    let mut lines = Vec::with_capacity(body.len() + 2);

    // Header row
    let mut header_spans = Vec::new();
    for (col, width) in widths.iter().enumerate() {
        if col > 0 {
            header_spans.push(Span::styled(" │ ", separator_style));
        }
        let cell = header.get(col).copied().unwrap_or("");
        let pad = width.saturating_sub(UnicodeWidthStr::width(cell));
        header_spans.extend(inline_spans(cell, header_style, theme));
        if pad > 0 {
            header_spans.push(Span::styled(" ".repeat(pad), header_style));
        }
    }
    lines.push(Line::from(header_spans));

    // Divider row
    let mut divider_spans = Vec::new();
    for (col, width) in widths.iter().enumerate() {
        if col > 0 {
            divider_spans.push(Span::styled("─┼─", separator_style));
        }
        divider_spans.push(Span::styled("─".repeat(*width), separator_style));
    }
    lines.push(Line::from(divider_spans));

    // Body rows
    for row in body {
        let mut row_spans = Vec::new();
        for (col, width) in widths.iter().enumerate() {
            if col > 0 {
                row_spans.push(Span::styled(" │ ", separator_style));
            }
            let cell = row.get(col).copied().unwrap_or("");
            let pad = width.saturating_sub(UnicodeWidthStr::width(cell));
            row_spans.extend(inline_spans(cell, base, theme));
            if pad > 0 {
                row_spans.push(Span::styled(" ".repeat(pad), base));
            }
        }
        lines.push(Line::from(row_spans));
    }

    lines
}

fn inline_spans(line: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut cursor = 0;

    let inline_code_style = Style::default().fg(Color::Cyan).bg(INLINE_CODE_BG);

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
                    "`" => append_text_spans(&mut spans, content, inline_code_style, theme),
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
        let (token, suffix) = candidate.split_at(path_len);

        if !prefix.is_empty() {
            spans.push(Span::styled(prefix.to_owned(), base));
        }
        if let Some(style) = token_style(token, theme) {
            spans.push(Span::styled(token.to_owned(), style));
        } else if !token.is_empty() {
            spans.push(Span::styled(token.to_owned(), base));
        }
        if !suffix.is_empty() {
            spans.push(Span::styled(suffix.to_owned(), base));
        }
        if !whitespace.is_empty() {
            spans.push(Span::styled(whitespace.to_owned(), base));
        }
    }
}

fn token_style(token: &str, theme: &Theme) -> Option<Style> {
    if token.is_empty() {
        return None;
    }

    if is_url(token) {
        return Some(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::UNDERLINED),
        );
    }

    if token.starts_with('@') && token.len() > 1 {
        return Some(theme.attachment);
    }
    if token.contains('@') {
        return None;
    }

    if is_slash_command(token) {
        return Some(Style::default().fg(Color::LightCyan));
    }

    if matches!(token, "." | ".." | "~") || token.ends_with('/') || token.ends_with('\\') {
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

fn is_url(token: &str) -> bool {
    token.starts_with("http://") || token.starts_with("https://")
}

fn is_slash_command(token: &str) -> bool {
    let Some(command) = token.strip_prefix('/') else {
        return false;
    };
    !command.is_empty()
        && !command.contains('/')
        && !command.contains('\\')
        && command
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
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

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn renders_heading_levels_with_distinct_colors() {
        let theme = Theme::default();
        let lines = render_markdown("# H1\n## H2\n### H3\n#### H4", theme.assistant, &theme);

        assert_eq!(lines[0].spans[0].content, "H1");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Cyan));
        assert!(lines[0].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD));

        assert_eq!(lines[1].spans[0].content, "H2");
        assert_eq!(lines[1].spans[0].style.fg, Some(Color::LightBlue));
        assert!(lines[1].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD));

        assert_eq!(lines[2].spans[0].content, "H3");
        assert_eq!(lines[2].spans[0].style.fg, Some(Color::Yellow));
        assert!(lines[2].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD));

        assert_eq!(lines[3].spans[0].content, "H4");
        assert_eq!(lines[3].spans[0].style.fg, Some(Color::Yellow));
    }

    #[test]
    fn renders_bold_italic_and_inline_code() {
        let theme = Theme::default();
        let lines = render_markdown("**bold** *italic* `code`", theme.assistant, &theme);

        assert!(lines[0].spans.iter().any(|span| {
            span.content == "bold" && span.style.add_modifier.contains(Modifier::BOLD)
        }));
        assert!(lines[0].spans.iter().any(|span| {
            span.content == "italic" && span.style.add_modifier.contains(Modifier::ITALIC)
        }));
        assert!(lines[0].spans.iter().any(|span| {
            span.content == "code"
                && span.style.fg == Some(Color::Cyan)
                && span.style.bg == Some(INLINE_CODE_BG)
        }));
    }

    #[test]
    fn renders_closed_and_unclosed_fenced_code_blocks() {
        let theme = Theme::default();
        let closed = render_markdown("```rust\nlet x = 1;\n```", theme.assistant, &theme);
        assert_eq!(closed.len(), 3);
        assert_eq!(line_text(&closed[0]), "╭─ rust");
        assert_eq!(line_text(&closed[1]), "│ let x = 1;");
        assert_eq!(closed[1].spans[1].style.bg, Some(CODE_BLOCK_BG));
        assert_eq!(line_text(&closed[2]), "╰─");

        let unclosed = render_markdown("```python\nprint('hi')", theme.assistant, &theme);
        assert_eq!(unclosed.len(), 2);
        assert_eq!(line_text(&unclosed[0]), "╭─ python");
        assert_eq!(line_text(&unclosed[1]), "│ print('hi')");
    }

    #[test]
    fn renders_bullet_numbered_lists_and_blockquotes() {
        let theme = Theme::default();
        let lines = render_markdown(
            "- bullet\n* star\n1. first\n12. twelfth\n> quote",
            theme.assistant,
            &theme,
        );

        assert_eq!(lines[0].spans[0].content, "• ");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Cyan));
        assert_eq!(lines[1].spans[0].content, "• ");
        assert_eq!(lines[2].spans[0].content, "1. ");
        assert_eq!(lines[2].spans[0].style.fg, Some(Color::Cyan));
        assert_eq!(lines[3].spans[0].content, "12. ");
        assert_eq!(lines[3].spans[0].style.fg, Some(Color::Cyan));
        assert_eq!(lines[4].spans[0].content, "│ ");
        assert_eq!(lines[4].spans[0].style, theme.muted);
    }

    #[test]
    fn renders_aligned_markdown_tables() {
        let theme = Theme::default();
        let table = "| Name | Role |\n| --- | --- |\n| Nonius | Rust Agent |\n| AI | Assistant |";
        let lines = render_markdown(table, theme.assistant, &theme);

        assert_eq!(lines.len(), 4);
        assert_eq!(line_text(&lines[0]), "Name   │ Role      ");
        assert!(lines[0].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD));
        assert_eq!(line_text(&lines[1]), "───────┼───────────");
        assert_eq!(line_text(&lines[2]), "Nonius │ Rust Agent");
        assert_eq!(line_text(&lines[3]), "AI     │ Assistant ");
    }

    #[test]
    fn renders_status_badges() {
        let theme = Theme::default();

        let info = status_badge("Info", &theme);
        assert_eq!(info.content, "Info");
        assert_eq!(info.style.fg, Some(Color::Cyan));

        let warn = status_badge("Warn", &theme);
        assert_eq!(warn.content, "Warn");
        assert_eq!(warn.style.fg, Some(Color::Yellow));

        let err = status_badge("Error", &theme);
        assert_eq!(err.content, "Error");
        assert_eq!(err.style.fg, Some(Color::LightRed));

        let ok = status_badge("OK", &theme);
        assert_eq!(ok.content, "OK");
        assert_eq!(ok.style.fg, Some(Color::LightGreen));

        let running = status_badge("Running", &theme);
        assert_eq!(running.content, "Running");
        assert_eq!(running.style.fg, Some(Color::LightCyan));

        assert_eq!(status_badge("You", &theme).style, theme.user);
        assert_eq!(
            status_badge("Nonius", &theme).style.fg,
            Some(Color::Cyan)
        );
        assert_eq!(status_badge("Other", &theme).style, theme.muted);
    }

    #[test]
    fn styles_urls_paths_line_numbers_home_mentions_and_commands() {
        let theme = Theme::default();
        let text = "See https://example.com, edit path/to/file.rs:42 and ~/.nonius/config.toml, check crates/agent, ask @notes.md, run /help and /mode.";
        let lines = render_markdown(text, theme.assistant, &theme);
        let spans = &lines[0].spans;

        assert!(spans.iter().any(|span| {
            span.content == "https://example.com"
                && span.style.fg == Some(Color::Cyan)
                && span.style.add_modifier.contains(Modifier::UNDERLINED)
        }));
        assert!(spans
            .iter()
            .any(|span| span.content == "path/to/file.rs:42" && span.style == theme.path_file));
        assert!(spans
            .iter()
            .any(|span| span.content == "~/.nonius/config.toml" && span.style == theme.path_file));
        assert!(spans
            .iter()
            .any(|span| span.content == "crates/agent" && span.style == theme.path_directory));
        assert!(spans
            .iter()
            .any(|span| span.content == "@notes.md" && span.style == theme.attachment));
        assert!(spans
            .iter()
            .any(|span| span.content == "/help" && span.style.fg == Some(Color::LightCyan)));
        assert!(spans
            .iter()
            .any(|span| span.content == "/mode" && span.style.fg == Some(Color::LightCyan)));
    }

    #[test]
    fn handles_unclosed_streaming_spans_without_panic() {
        let theme = Theme::default();
        let partial = "**unclosed bold and `code\n```rust\nfn main() {";
        let lines = render_markdown(partial, theme.assistant, &theme);

        assert_eq!(lines.len(), 3);
        assert!(line_text(&lines[0]).contains("**unclosed"));
        assert_eq!(line_text(&lines[1]), "╭─ rust");
        assert_eq!(line_text(&lines[2]), "│ fn main() {");
    }
}
