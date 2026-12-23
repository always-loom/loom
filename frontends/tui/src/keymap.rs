//! Map Crossterm events to editor actions and built-in commands.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use nonius_core::SubmitKey;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyAction {
    Submit,
    Newline,
    Insert(char),
    Indent,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Escape,
    ControlC,
}

pub fn map_key(key: KeyEvent, submit_key: SubmitKey) -> Option<KeyAction> {
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return None;
    }

    match (key.code, key.modifiers) {
        (KeyCode::Char('c'), modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(KeyAction::ControlC)
        }
        (KeyCode::Enter, modifiers) => {
            let submit = match submit_key {
                SubmitKey::Enter => {
                    return match modifiers {
                        KeyModifiers::NONE => Some(KeyAction::Submit),
                        KeyModifiers::SHIFT | KeyModifiers::ALT => Some(KeyAction::Newline),
                        _ => None,
                    };
                }
                SubmitKey::Control => modifiers.contains(KeyModifiers::CONTROL),
                SubmitKey::Alt => modifiers == KeyModifiers::ALT,
                SubmitKey::ControlShift => {
                    modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                }
            };
            Some(if submit {
                KeyAction::Submit
            } else {
                KeyAction::Newline
            })
        }
        (KeyCode::Char('a'), modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(KeyAction::Home)
        }
        (KeyCode::Char('e'), modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(KeyAction::End)
        }
        (KeyCode::Char(character), modifiers)
            if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT =>
        {
            Some(KeyAction::Insert(character))
        }
        (KeyCode::Tab, modifiers) if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT => {
            Some(KeyAction::Indent)
        }
        (KeyCode::Backspace, modifiers) if modifiers.is_empty() => Some(KeyAction::Backspace),
        (KeyCode::Delete, modifiers) if modifiers.is_empty() => Some(KeyAction::Delete),
        (KeyCode::Left, modifiers) if modifiers.is_empty() => Some(KeyAction::Left),
        (KeyCode::Right, modifiers) if modifiers.is_empty() => Some(KeyAction::Right),
        (KeyCode::Up, modifiers) if modifiers.is_empty() => Some(KeyAction::Up),
        (KeyCode::Down, modifiers) if modifiers.is_empty() => Some(KeyAction::Down),
        (KeyCode::Home, modifiers) if modifiers.is_empty() => Some(KeyAction::Home),
        (KeyCode::End, modifiers) if modifiers.is_empty() => Some(KeyAction::End),
        (KeyCode::PageUp, modifiers) if modifiers.is_empty() => Some(KeyAction::PageUp),
        (KeyCode::PageDown, modifiers) if modifiers.is_empty() => Some(KeyAction::PageDown),
        (KeyCode::Esc, modifiers) if modifiers.is_empty() => Some(KeyAction::Escape),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_default_submit_and_newline_shortcuts() {
        for (modifiers, action) in [
            (KeyModifiers::NONE, Some(KeyAction::Submit)),
            (KeyModifiers::SHIFT, Some(KeyAction::Newline)),
            (KeyModifiers::ALT, Some(KeyAction::Newline)),
            (KeyModifiers::CONTROL, None),
        ] {
            assert_eq!(
                map_key(
                    KeyEvent::new(KeyCode::Enter, modifiers),
                    SubmitKey::default()
                ),
                action
            );
        }
    }

    #[test]
    fn preserves_configured_submit_and_unmodified_newline_shortcuts() {
        for (submit_key, modifiers) in [
            (SubmitKey::Control, KeyModifiers::CONTROL),
            (SubmitKey::Alt, KeyModifiers::ALT),
            (
                SubmitKey::ControlShift,
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
        ] {
            assert_eq!(
                map_key(KeyEvent::new(KeyCode::Enter, modifiers), submit_key),
                Some(KeyAction::Submit)
            );
            assert_eq!(
                map_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    submit_key
                ),
                Some(KeyAction::Newline)
            );
        }
    }
}
