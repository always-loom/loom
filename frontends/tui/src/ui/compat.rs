//! `NO_COLOR` and ASCII fallback helpers for terminal compatibility.

#![allow(dead_code)]

use ratatui::style::{Modifier, Style};
use ratatui::widgets::BorderType;

use crate::theme::Theme;

const PRESERVED_MODIFIERS: Modifier = Modifier::BOLD
    .union(Modifier::ITALIC)
    .union(Modifier::UNDERLINED);

/// Returns `true` when the `NO_COLOR` environment variable is set and non-empty.
pub fn is_no_color() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
}

/// Returns `true` when running in a dumb terminal (`TERM=dumb`) or with `NONIUS_ASCII=1`.
pub fn is_ascii_term() -> bool {
    std::env::var_os("TERM").is_some_and(|v| v == "dumb")
        || std::env::var_os("NONIUS_ASCII").is_some_and(|v| v == "1")
}

fn strip_style(style: Style) -> Style {
    Style::default().add_modifier(style.add_modifier & PRESERVED_MODIFIERS)
}

/// Clears foreground and background colors on every style in `theme` while
/// preserving `BOLD`, `ITALIC`, and `UNDERLINED` modifiers for `NO_COLOR` output.
pub fn strip_theme_colors(theme: Theme) -> Theme {
    Theme {
        title: strip_style(theme.title),
        border: strip_style(theme.border),
        border_focused: strip_style(theme.border_focused),
        border_ready: strip_style(theme.border_ready),
        border_plan: strip_style(theme.border_plan),
        border_error: strip_style(theme.border_error),
        badge_trusted: strip_style(theme.badge_trusted),
        badge_untrusted: strip_style(theme.badge_untrusted),
        badge_mode_build: strip_style(theme.badge_mode_build),
        badge_mode_plan: strip_style(theme.badge_mode_plan),
        muted: strip_style(theme.muted),
        user: strip_style(theme.user),
        assistant: strip_style(theme.assistant),
        notice: strip_style(theme.notice),
        error: strip_style(theme.error),
        heading: strip_style(theme.heading),
        code: strip_style(theme.code),
        path_directory: strip_style(theme.path_directory),
        path_file: strip_style(theme.path_file),
        attachment: strip_style(theme.attachment),
        cursor: strip_style(theme.cursor),
        diff_add: strip_style(theme.diff_add),
        diff_remove: strip_style(theme.diff_remove),
    }
}

/// Renders a context usage bar using `#`/`-` in ASCII mode and `█`/`░` in Unicode mode.
pub fn context_bar_for_mode(used: u32, capacity: u32, width: usize, ascii: bool) -> String {
    if width == 0 {
        return String::new();
    }
    let filled = if capacity == 0 {
        0
    } else {
        let ratio = (used as f64 / capacity as f64).clamp(0.0, 1.0);
        ((ratio * width as f64).round() as usize).min(width)
    };
    let (fill_ch, empty_ch) = if ascii { ('#', '-') } else { ('█', '░') };
    let mut bar = String::with_capacity(width * fill_ch.len_utf8().max(empty_ch.len_utf8()));
    for _ in 0..filled {
        bar.push(fill_ch);
    }
    for _ in filled..width {
        bar.push(empty_ch);
    }
    bar
}

/// Returns `BorderType::Plain` in ASCII mode and `BorderType::Rounded` in Unicode mode.
pub fn border_type_for_mode(ascii: bool) -> BorderType {
    if ascii {
        BorderType::Plain
    } else {
        BorderType::Rounded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_theme_colors_removes_fg_and_bg_keeps_modifiers() {
        let stripped = strip_theme_colors(Theme::default());
        let styles = [
            stripped.title,
            stripped.border,
            stripped.border_focused,
            stripped.border_ready,
            stripped.border_plan,
            stripped.border_error,
            stripped.badge_trusted,
            stripped.badge_untrusted,
            stripped.badge_mode_build,
            stripped.badge_mode_plan,
            stripped.muted,
            stripped.user,
            stripped.assistant,
            stripped.notice,
            stripped.error,
            stripped.heading,
            stripped.code,
            stripped.path_directory,
            stripped.path_file,
            stripped.attachment,
            stripped.cursor,
            stripped.diff_add,
            stripped.diff_remove,
        ];
        for style in styles {
            assert_eq!(style.fg, None);
            assert_eq!(style.bg, None);
        }
        assert!(stripped.title.add_modifier.contains(Modifier::BOLD));
        assert!(stripped.attachment.add_modifier.contains(Modifier::BOLD));
        assert!(stripped
            .path_file
            .add_modifier
            .contains(Modifier::UNDERLINED));
    }

    #[test]
    fn context_bar_uses_ascii_when_enabled() {
        assert_eq!(context_bar_for_mode(50, 100, 10, true), "#####-----");
        assert_eq!(context_bar_for_mode(0, 100, 4, true), "----");
        assert_eq!(context_bar_for_mode(100, 100, 4, true), "####");
        assert_eq!(context_bar_for_mode(50, 0, 4, true), "----");
        assert_eq!(context_bar_for_mode(50, 100, 0, true), "");
        assert_eq!(context_bar_for_mode(50, 100, 4, false), "██░░");
    }

    #[test]
    fn border_type_falls_back_to_plain_in_ascii_mode() {
        assert_eq!(border_type_for_mode(true), BorderType::Plain);
        assert_eq!(border_type_for_mode(false), BorderType::Rounded);
    }
}
