//! Crossterm event normalization for bracketed paste and paste bursts.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent};
use std::time::Duration;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputAction {
    Key(KeyEvent),
    Paste(String),
    Mouse(MouseEvent),
}

pub struct InputNormalizer {
    enabled: bool,
    threshold: Duration,
    min_chars: usize,
    pending: Vec<KeyEvent>,
    burst_text: String,
    last_event: Option<Duration>,
    burst_started: bool,
}

impl InputNormalizer {
    pub fn new(enabled: bool, threshold: Duration, min_chars: usize) -> Self {
        Self {
            enabled,
            threshold,
            min_chars: min_chars.max(1),
            pending: Vec::new(),
            burst_text: String::new(),
            last_event: None,
            burst_started: false,
        }
    }

    pub fn process(&mut self, event: Event, now: Duration) -> Vec<InputAction> {
        match event {
            Event::Paste(text) => {
                let mut actions = self.flush_pending();
                actions.push(InputAction::Paste(sanitize_paste(&text)));
                actions
            }
            Event::Mouse(mouse) => {
                let mut actions = self.flush_pending();
                actions.push(InputAction::Mouse(mouse));
                actions
            }
            Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                self.process_key(key, now)
            }
            _ => Vec::new(),
        }
    }

    pub fn flush(&mut self, now: Duration) -> Vec<InputAction> {
        let Some(last_event) = self.last_event else {
            return Vec::new();
        };
        let limit = if self.burst_started {
            self.threshold.saturating_mul(2)
        } else {
            self.threshold
        };
        if now.saturating_sub(last_event) <= limit {
            return Vec::new();
        }
        self.flush_pending()
    }

    fn process_key(&mut self, key: KeyEvent, now: Duration) -> Vec<InputAction> {
        let Some(character) = burst_character(key) else {
            let mut actions = self.flush_pending();
            actions.push(InputAction::Key(key));
            return actions;
        };

        if !self.enabled {
            return vec![InputAction::Key(key)];
        }

        let mut actions = Vec::new();
        if let Some(last_event) = self.last_event {
            let elapsed = now.saturating_sub(last_event);
            let limit = if self.burst_started {
                self.threshold.saturating_mul(2)
            } else {
                self.threshold
            };
            if elapsed > limit {
                actions.extend(self.flush_pending());
            }
        }

        self.last_event = Some(now);
        if self.burst_started {
            self.burst_text.push(character);
        } else {
            self.pending.push(key);
            if let Some(character) = key_text(key) {
                self.burst_text.push(character);
            }
            if self.burst_text.chars().count() >= self.min_chars {
                self.pending.clear();
                self.burst_started = true;
            }
        }
        actions
    }

    fn flush_pending(&mut self) -> Vec<InputAction> {
        self.last_event = None;
        if self.burst_started {
            self.burst_started = false;
            self.pending.clear();
            let text = sanitize_paste(&std::mem::take(&mut self.burst_text));
            return if text.is_empty() {
                Vec::new()
            } else {
                vec![InputAction::Paste(text)]
            };
        }

        self.burst_text.clear();
        self.pending.drain(..).map(InputAction::Key).collect()
    }
}

pub fn sanitize_paste(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .chars()
        .filter(|character| *character == '\n' || *character == '\t' || !character.is_control())
        .collect()
}

fn burst_character(key: KeyEvent) -> Option<char> {
    if !(key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) {
        return None;
    }
    key_text(key)
}

fn key_text(key: KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(character) if !character.is_control() => Some(character),
        KeyCode::Enter => Some('\n'),
        KeyCode::Tab => Some('\t'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn instant(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn combines_fast_input_and_enter_into_a_sanitized_paste() {
        let mut normalizer = InputNormalizer::new(true, Duration::from_millis(10), 3);
        assert!(normalizer
            .process(key(KeyCode::Char('a')), instant(0))
            .is_empty());
        assert!(normalizer
            .process(key(KeyCode::Enter), instant(3))
            .is_empty());
        assert!(normalizer
            .process(key(KeyCode::Char('b')), instant(6))
            .is_empty());
        let actions = normalizer.flush(instant(27));
        assert_eq!(actions, [InputAction::Paste("a\nb".into())]);
    }

    #[test]
    fn returns_short_fast_typing_as_regular_keys() {
        let mut normalizer = InputNormalizer::new(true, Duration::from_millis(10), 3);
        normalizer.process(key(KeyCode::Char('a')), instant(0));
        normalizer.process(key(KeyCode::Char('b')), instant(3));
        assert_eq!(
            normalizer.flush(instant(14)),
            [
                InputAction::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
                InputAction::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
            ]
        );
    }

    #[test]
    fn bracketed_paste_is_sanitized_and_releases_are_ignored() {
        let mut normalizer = InputNormalizer::new(true, Duration::from_millis(10), 3);
        assert_eq!(
            normalizer.process(Event::Paste("a\r\nb\r\u{1b}c".into()), instant(0)),
            [InputAction::Paste("a\nb\nc".into())]
        );
        let mut release = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert!(normalizer
            .process(Event::Key(release), instant(1))
            .is_empty());
    }

    #[test]
    fn press_and_repeat_key_events_participate_in_burst_detection() {
        let mut normalizer = InputNormalizer::new(true, Duration::from_millis(10), 3);
        for (character, kind, at) in [
            ('a', KeyEventKind::Press, 0),
            ('b', KeyEventKind::Repeat, 2),
            ('c', KeyEventKind::Repeat, 4),
        ] {
            let mut key = KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE);
            key.kind = kind;
            normalizer.process(Event::Key(key), instant(at));
        }
        assert_eq!(
            normalizer.flush(instant(25)),
            [InputAction::Paste("abc".into())]
        );
    }

    #[test]
    fn disabled_burst_detection_preserves_key_events() {
        let mut normalizer = InputNormalizer::new(false, Duration::from_millis(10), 3);
        assert_eq!(
            normalizer.process(key(KeyCode::Char('x')), instant(0)),
            [InputAction::Key(KeyEvent::new(
                KeyCode::Char('x'),
                KeyModifiers::NONE
            ))]
        );
    }
}
