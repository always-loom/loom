//! Pemetaan event Crossterm ke aksi editor dan perintah bawaan.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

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

pub fn map_key(key: KeyEvent) -> Option<KeyAction> {
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return None;
    }

    match (key.code, key.modifiers) {
        (KeyCode::Char('c'), modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(KeyAction::ControlC)
        }
        (KeyCode::Enter, modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
            Some(KeyAction::Submit)
        }
        (KeyCode::Enter, _) => Some(KeyAction::Newline),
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
    fn maps_multiline_and_submit_keys_separately() {
        assert_eq!(
            map_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Some(KeyAction::Newline)
        );
        assert_eq!(
            map_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
            Some(KeyAction::Submit)
        );
    }
}
