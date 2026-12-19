//! Shared colors and styles for the terminal interface.

use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub title: Style,
    pub border: Style,
    pub border_focused: Style,
    pub border_ready: Style,
    pub border_plan: Style,
    pub border_error: Style,
    pub badge_trusted: Style,
    pub badge_untrusted: Style,
    pub badge_mode_build: Style,
    pub badge_mode_plan: Style,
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
            border_focused: Style::default().fg(Color::Cyan),
            border_ready: Style::default().fg(Color::Green),
            border_plan: Style::default().fg(Color::Yellow),
            border_error: Style::default().fg(Color::Red),
            badge_trusted: Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
            badge_untrusted: Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            badge_mode_build: Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            badge_mode_plan: Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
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
