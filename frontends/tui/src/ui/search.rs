//! Conversation search (`Ctrl+F`) with match highlighting and draft auto-save.

use std::collections::HashMap;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io;
#[cfg(test)]
use std::path::Path;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::theme::Theme;

/// A single non-overlapping match within rendered transcript lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
}

/// Interactive state for conversation search (`Ctrl+F`).
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    pub active: bool,
    pub query: String,
    pub matches: Vec<SearchMatch>,
    pub current: usize,
}

impl SearchState {
    pub fn open(&mut self) {
        self.active = true;
    }

    pub fn close(&mut self) {
        self.active = false;
    }

    #[cfg(test)]
    pub fn set_query(&mut self, query: String, lines: &[String]) {
        self.query = query;
        self.matches = find_matches(lines, &self.query);
        self.current = 0;
    }

    pub fn insert_char(&mut self, ch: char, lines: &[String]) {
        self.query.push(ch);
        self.matches = find_matches(lines, &self.query);
        self.current = 0;
    }

    pub fn backspace(&mut self, lines: &[String]) {
        self.query.pop();
        self.matches = find_matches(lines, &self.query);
        self.current = 0;
    }

    pub fn refresh(&mut self, lines: &[String]) {
        self.matches = find_matches(lines, &self.query);
        if self.matches.is_empty() {
            self.current = 0;
        } else if self.current >= self.matches.len() {
            self.current = self.matches.len() - 1;
        }
    }

    pub fn next_match(&mut self) -> Option<&SearchMatch> {
        if self.matches.is_empty() {
            return None;
        }
        self.current = (self.current + 1) % self.matches.len();
        self.matches.get(self.current)
    }

    pub fn prev_match(&mut self) -> Option<&SearchMatch> {
        if self.matches.is_empty() {
            return None;
        }
        self.current = if self.current == 0 {
            self.matches.len() - 1
        } else {
            self.current - 1
        };
        self.matches.get(self.current)
    }

    #[cfg(test)]
    pub fn current_match(&self) -> Option<&SearchMatch> {
        self.matches.get(self.current)
    }

    pub fn status_label(&self) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        if self.matches.is_empty() {
            "no matches".to_string()
        } else {
            format!("{}/{}", self.current + 1, self.matches.len())
        }
    }
}

/// Case-insensitive, non-overlapping substring search across transcript lines.
///
/// `col_start` and `col_end` are character offsets within each line.
pub fn find_matches(lines: &[String], query: &str) -> Vec<SearchMatch> {
    if query.is_empty() {
        return Vec::new();
    }

    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();

    for (line_idx, line) in lines.iter().enumerate() {
        let mut folded = Vec::new();
        let mut char_origins = Vec::new();
        for (char_idx, ch) in line.chars().enumerate() {
            for lower in ch.to_lowercase() {
                folded.push(lower);
                char_origins.push(char_idx);
            }
        }

        if folded.len() < needle.len() {
            continue;
        }

        let mut i = 0;
        while i + needle.len() <= folded.len() {
            if folded[i..i + needle.len()] == needle[..] {
                let col_start = char_origins[i];
                let col_end = char_origins[i + needle.len() - 1] + 1;
                matches.push(SearchMatch {
                    line: line_idx,
                    col_start,
                    col_end,
                });
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }

    matches
}

/// Render a compact 1-line search bar.
pub fn render_search_bar(frame: &mut Frame, area: Rect, state: &SearchState, theme: &Theme) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let mut spans = vec![
        Span::styled("Find: ", theme.title),
        Span::styled(state.query.clone(), theme.assistant),
        Span::styled("▌", theme.cursor),
    ];

    let status = state.status_label();
    if !status.is_empty() {
        let status_style = if state.matches.is_empty() {
            theme.error
        } else {
            theme.badge_mode_plan
        };
        spans.push(Span::raw("  "));
        spans.push(Span::styled(status, status_style));
    }

    spans.push(Span::styled(
        "  Enter/n next · Shift+Enter/N prev · Esc close",
        theme.muted,
    ));

    let bar = Paragraph::new(Line::from(spans)).style(Style::default().bg(Color::Rgb(24, 28, 36)));
    frame.render_widget(bar, area);
}

/// Highlight all search matches in `text`.
///
/// Non-current matches use a muted yellow background; the current match uses
/// a bright yellow background with black foreground.
pub fn highlight_matches(text: Text<'static>, state: &SearchState) -> Text<'static> {
    if state.matches.is_empty() {
        return text;
    }

    let match_style = Style::default().bg(Color::Rgb(90, 80, 20));
    let current_style = Style::default()
        .bg(Color::Yellow)
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);

    let mut by_line: HashMap<usize, Vec<(usize, usize, bool)>> = HashMap::new();
    for (idx, m) in state.matches.iter().enumerate() {
        by_line
            .entry(m.line)
            .or_default()
            .push((m.col_start, m.col_end, idx == state.current));
    }

    let lines: Vec<_> = text
        .lines
        .into_iter()
        .enumerate()
        .map(|(line_idx, line)| match by_line.get(&line_idx) {
            Some(ranges) => apply_line_highlights(line, ranges, match_style, current_style),
            None => line,
        })
        .collect();

    Text::from(lines)
}

fn apply_line_highlights(
    line: Line<'static>,
    ranges: &[(usize, usize, bool)],
    match_style: Style,
    current_style: Style,
) -> Line<'static> {
    let mut new_spans: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;

    for span in line.spans {
        let base_style = span.style;
        let span_chars: Vec<char> = span.content.chars().collect();
        let span_start = col;
        let span_end = col + span_chars.len();

        let mut cursor = 0usize;
        for &(r_start, r_end, is_current) in ranges {
            if r_end <= span_start + cursor || r_start >= span_end {
                continue;
            }
            let local_start = r_start.saturating_sub(span_start).max(cursor);
            let local_end = r_end.saturating_sub(span_start).min(span_chars.len());
            if local_start >= local_end {
                continue;
            }
            if local_start > cursor {
                let prefix: String = span_chars[cursor..local_start].iter().collect();
                new_spans.push(Span::styled(prefix, base_style));
            }
            let seg: String = span_chars[local_start..local_end].iter().collect();
            let style = base_style.patch(if is_current {
                current_style
            } else {
                match_style
            });
            new_spans.push(Span::styled(seg, style));
            cursor = local_end;
        }

        if cursor < span_chars.len() {
            let tail: String = span_chars[cursor..].iter().collect();
            new_spans.push(Span::styled(tail, base_style));
        }

        col = span_end;
    }

    Line::from(new_spans).style(line.style)
}

/// In-memory and file-backed composer draft storage.
#[derive(Clone, Debug, Default)]
pub struct DraftStore {
    drafts: HashMap<String, String>,
}

impl DraftStore {
    pub fn save(&mut self, key: impl Into<String>, text: impl Into<String>) {
        let key = key.into();
        let text = text.into();
        if text.trim().is_empty() {
            self.drafts.remove(&key);
        } else {
            self.drafts.insert(key, text);
        }
    }

    pub fn take(&mut self, key: &str) -> Option<String> {
        self.drafts.remove(key)
    }

    #[cfg(test)]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.drafts.get(key).map(String::as_str)
    }

    /// Persist the draft for `key` to `path` atomically via a `.tmp` file + rename.
    ///
    /// Removes `path` if the draft is missing or trimmed empty.
    #[cfg(test)]
    pub fn save_to_file(&self, path: &Path, key: &str) -> io::Result<()> {
        match self.drafts.get(key) {
            Some(text) if !text.trim().is_empty() => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let tmp_path = path.with_extension("tmp");
                fs::write(&tmp_path, text.as_bytes())?;
                fs::rename(&tmp_path, path)?;
                Ok(())
            }
            _ => match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err),
            },
        }
    }

    /// Load a non-empty draft from `path`.
    #[cfg(test)]
    pub fn load_from_file(path: &Path) -> Option<String> {
        let content = fs::read_to_string(path).ok()?;
        if content.trim().is_empty() {
            None
        } else {
            Some(content)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn sample_lines() -> Vec<String> {
        vec![
            "Hello world, hello Rust".to_string(),
            "No match on this line".to_string(),
            "HELLO again! aaa".to_string(),
        ]
    }

    #[test]
    fn find_matches_case_insensitive_multiple_and_empty() {
        let lines = sample_lines();
        assert!(find_matches(&lines, "").is_empty());

        let matches = find_matches(&lines, "hello");
        assert_eq!(
            matches,
            vec![
                SearchMatch {
                    line: 0,
                    col_start: 0,
                    col_end: 5
                },
                SearchMatch {
                    line: 0,
                    col_start: 13,
                    col_end: 18
                },
                SearchMatch {
                    line: 2,
                    col_start: 0,
                    col_end: 5
                },
            ]
        );

        // Non-overlapping check: "aaa" with query "aa" produces one match.
        let overlap = find_matches(&lines, "aa");
        assert_eq!(
            overlap,
            vec![SearchMatch {
                line: 2,
                col_start: 13,
                col_end: 15
            }]
        );
    }

    #[test]
    fn search_state_navigation_wraps_and_formats_status() {
        let lines = sample_lines();
        let mut state = SearchState::default();
        assert_eq!(state.status_label(), "");

        state.open();
        assert!(state.active);

        state.set_query("hello".to_string(), &lines);
        assert_eq!(state.status_label(), "1/3");
        assert_eq!(
            state.current_match(),
            Some(&SearchMatch {
                line: 0,
                col_start: 0,
                col_end: 5
            })
        );

        assert_eq!(
            state.prev_match(),
            Some(&SearchMatch {
                line: 2,
                col_start: 0,
                col_end: 5
            })
        );
        assert_eq!(state.status_label(), "3/3");

        assert_eq!(
            state.next_match(),
            Some(&SearchMatch {
                line: 0,
                col_start: 0,
                col_end: 5
            })
        );
        assert_eq!(state.status_label(), "1/3");

        state.set_query("missing".to_string(), &lines);
        assert_eq!(state.status_label(), "no matches");
        assert!(state.next_match().is_none());
        assert!(state.prev_match().is_none());

        state.close();
        assert!(!state.active);
    }

    #[test]
    fn highlight_matches_styles_current_distinctly() {
        let lines = vec!["foo bar foo".to_string()];
        let mut state = SearchState::default();
        state.set_query("foo".to_string(), &lines);
        state.next_match(); // current = 1 (second "foo")

        let text = Text::from(Line::from("foo bar foo"));
        let highlighted = highlight_matches(text, &state);
        let spans = &highlighted.lines[0].spans;

        let first = spans.iter().find(|s| s.content == "foo").unwrap();
        let last = spans.iter().rev().find(|s| s.content == "foo").unwrap();
        assert_eq!(first.style.bg, Some(Color::Rgb(90, 80, 20)));
        assert_eq!(last.style.bg, Some(Color::Yellow));
        assert_eq!(last.style.fg, Some(Color::Black));
    }

    #[test]
    fn draft_store_memory_and_file_roundtrip() {
        let mut store = DraftStore::default();
        store.save("session-1", "draft body");
        assert_eq!(store.get("session-1"), Some("draft body"));

        // Saving whitespace-only removes the entry.
        store.save("session-1", "   \n\t ");
        assert_eq!(store.get("session-1"), None);

        store.save("session-2", "hello draft");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("nonius-draft-test-{nanos}.txt"));

        store.save_to_file(&path, "session-2").unwrap();
        assert_eq!(
            DraftStore::load_from_file(&path).as_deref(),
            Some("hello draft")
        );

        assert_eq!(store.take("session-2").as_deref(), Some("hello draft"));
        assert_eq!(store.get("session-2"), None);

        // Saving missing/empty key removes the file.
        store.save_to_file(&path, "session-2").unwrap();
        assert!(DraftStore::load_from_file(&path).is_none());
    }
}
