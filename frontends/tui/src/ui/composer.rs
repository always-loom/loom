//! Shared rounded-border widget builders for the conversation, composer, and pickers.

use crate::theme::Theme;
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
    Frame,
};

/// Accent tone for a framed TUI surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderTone {
    Unfocused,
    Focused,
    Ready,
    Plan,
    Error,
}

impl BorderTone {
    /// Return the border [`Style`] for this tone.
    pub fn style(self, theme: &Theme) -> Style {
        match self {
            Self::Unfocused => theme.border,
            Self::Focused => theme.border_focused,
            Self::Ready => theme.border_ready,
            Self::Plan => theme.border_plan,
            Self::Error => theme.border_error,
        }
    }
}

/// Framed block for the conversation pane with rounded borders and horizontal padding.
pub fn conversation_block(tone: BorderTone, theme: &Theme) -> Block<'static> {
    Block::default()
        .title(Line::from(Span::styled(" Conversation ", theme.title)))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .border_style(tone.style(theme))
}

/// Framed block for the task composer with rounded borders, horizontal padding, and a clean title.
pub fn composer_block(tone: BorderTone, theme: &Theme) -> Block<'static> {
    Block::default()
        .title(Line::from(Span::styled(" Task ", theme.title)))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .border_style(tone.style(theme))
}

/// Framed block for inline pickers with rounded borders, horizontal padding, and focused accent.
pub fn picker_block(title: &str, theme: &Theme) -> Block<'static> {
    Block::default()
        .title(Line::from(Span::styled(
            format!(" {title} "),
            theme.title,
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .border_style(theme.border_focused)
}

/// Render the framed composer text inside `area`.
pub fn render_composer_frame(
    frame: &mut Frame,
    area: Rect,
    content: Text<'static>,
    scroll: u16,
    tone: BorderTone,
    theme: &Theme,
) {
    let widget = Paragraph::new(content)
        .scroll((scroll, 0))
        .block(composer_block(tone, theme));
    frame.render_widget(widget, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, style::Color, Terminal};

    fn row_text(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    #[test]
    fn composer_frame_uses_rounded_borders_padding_and_clean_title() {
        let theme = Theme::default();
        let backend = TestBackend::new(40, 5);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal
            .draw(|frame| {
                render_composer_frame(
                    frame,
                    frame.area(),
                    Text::from("hello"),
                    0,
                    BorderTone::Focused,
                    &theme,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "╭");
        assert_eq!(buffer[(39, 0)].symbol(), "╮");
        assert_eq!(buffer[(0, 4)].symbol(), "╰");
        assert_eq!(buffer[(39, 4)].symbol(), "╯");

        // Horizontal padding keeps text off the left border column.
        assert_eq!(buffer[(0, 1)].symbol(), "│");
        assert_eq!(buffer[(1, 1)].symbol(), " ");
        assert_eq!(buffer[(2, 1)].symbol(), "h");

        let top = row_text(buffer, 0);
        assert!(top.contains(" Task "));
        assert!(!top.contains("Enter submits"));
        assert!(!top.contains("Shift+Enter adds a line"));
    }

    #[test]
    fn border_tones_map_to_expected_theme_colors() {
        let theme = Theme::default();
        let cases = [
            (BorderTone::Unfocused, Color::DarkGray),
            (BorderTone::Focused, Color::Cyan),
            (BorderTone::Ready, Color::Green),
            (BorderTone::Plan, Color::Yellow),
            (BorderTone::Error, Color::Red),
        ];

        for (tone, expected_fg) in cases {
            let backend = TestBackend::new(24, 3);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| {
                    frame.render_widget(conversation_block(tone, &theme), frame.area());
                })
                .unwrap();

            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(0, 0)].symbol(), "╭");
            assert_eq!(buffer[(0, 0)].fg, expected_fg, "tone {tone:?}");
        }
    }

    #[test]
    fn picker_block_uses_rounded_focused_border() {
        let theme = Theme::default();
        let backend = TestBackend::new(24, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(picker_block("Models", &theme), frame.area());
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "╭");
        assert_eq!(buffer[(23, 0)].symbol(), "╮");
        assert_eq!(buffer[(0, 2)].symbol(), "╰");
        assert_eq!(buffer[(23, 2)].symbol(), "╯");
        assert_eq!(buffer[(0, 0)].fg, Color::Cyan);
        assert!(row_text(buffer, 0).contains(" Models "));
    }
}
