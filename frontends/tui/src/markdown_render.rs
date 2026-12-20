//! Render a small, safe Markdown subset as styled terminal text.
//!
//! Delegates to [`crate::ui::markdown`] for rich colored rendering.

pub use crate::ui::markdown::render_markdown;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use ratatui::style::{Color, Modifier};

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
            .any(|span| span.content == "code" && span.style.fg == Some(Color::Cyan)));
    }

    #[test]
    fn renders_fenced_code_with_frame() {
        let theme = Theme::default();
        let lines = render_markdown("```rust\nlet answer = 42;\n```", theme.assistant, &theme);

        assert_eq!(lines.len(), 3);
        assert!(lines[0].spans.iter().any(|span| span.content == "rust"));
        assert!(lines[1]
            .spans
            .iter()
            .any(|span| span.content == "let answer = 42;"));
        assert_eq!(lines[2].spans[0].content, "╰─");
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
