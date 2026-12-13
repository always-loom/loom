//! Shared colors and styles for the terminal interface.

use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub title: Style,
    pub border: Style,
    pub muted: Style,
    pub user: Style,
    pub assistant: Style,
    pub notice: Style,
    pub error: Style,
    pub heading: Style,
    pub code: Style,
    pub path_directory: Style,
    pub path_file: Style,
    pub attachment: Style,
    pub cursor: Style,
    pub diff_add: Style,
    pub diff_remove: Style,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            title: Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
            border: Style::default().fg(Color::DarkGray),
            muted: Style::default().fg(Color::DarkGray),
            user: Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
            assistant: Style::default().fg(Color::White),
            notice: Style::default().fg(Color::Gray),
            error: Style::default().fg(Color::Red),
            heading: Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
            code: Style::default().fg(Color::Gray),
            path_directory: Style::default().fg(Color::Green),
            path_file: Style::default()
                .fg(Color::LightBlue)
                .add_modifier(Modifier::UNDERLINED),
            attachment: Style::default()
                .fg(Color::White)
                .bg(Color::Rgb(35, 60, 95))
                .add_modifier(Modifier::BOLD),
            cursor: Style::default().fg(Color::Cyan),
            diff_add: Style::default().fg(Color::Green),
            diff_remove: Style::default().fg(Color::Red),
        }
    }
}
