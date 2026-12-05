//! Text selection mapped from terminal cells to source character positions.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextPosition {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection {
    pub anchor: TextPosition,
    pub focus: TextPosition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ScreenRow {
    cells: Vec<usize>,
    source_line: usize,
    end_column: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScreenMap {
    rows: Vec<ScreenRow>,
}

impl ScreenMap {
    pub fn new(lines: &[String], width: usize) -> Self {
        let width = width.max(1);
        let mut rows = Vec::new();
        for (source_line, line) in lines.iter().enumerate() {
            let mut cells = Vec::new();
            let mut column = 0;
            let mut char_index = 0;
            for grapheme in line.graphemes(true) {
                let char_width = UnicodeWidthStr::width(grapheme);
                if char_width == 0 {
                    char_index += grapheme.chars().count();
                    continue;
                }
                if column > 0 && column + char_width > width {
                    rows.push(ScreenRow {
                        cells: std::mem::take(&mut cells),
                        source_line,
                        end_column: char_index,
                    });
                    column = 0;
                }
                cells.extend(std::iter::repeat_n(char_index, char_width));
                column += char_width;
                char_index += grapheme.chars().count();
            }
            rows.push(ScreenRow {
                cells,
                source_line,
                end_column: char_count(line),
            });
        }
        if rows.is_empty() {
            rows.push(ScreenRow {
                cells: Vec::new(),
                source_line: 0,
                end_column: 0,
            });
        }
        Self { rows }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn position_at(&self, row: usize, column: usize) -> TextPosition {
        let Some(row) = self.rows.get(row) else {
            return TextPosition { line: 0, column: 0 };
        };
        let column = column.min(row.cells.len());
        let source_column = if column == row.cells.len() {
            row.end_column
        } else {
            row.cells[column]
        };
        TextPosition {
            line: row.source_line,
            column: source_column,
        }
    }

    pub fn selected_text(&self, lines: &[String], selection: Selection) -> String {
        let (start, end) = ordered(selection.anchor, selection.focus);
        let Some(start_line) = lines.get(start.line) else {
            return String::new();
        };
        if start.line == end.line {
            return take_chars(
                start_line,
                start.column,
                selected_end(start_line, end.column),
            );
        }

        let mut selected = Vec::new();
        selected.push(take_chars(start_line, start.column, char_count(start_line)));
        let last_line = end.line.min(lines.len().saturating_sub(1));
        for line in lines.iter().take(last_line).skip(start.line + 1) {
            selected.push(line.clone());
        }
        if let Some(line) = lines.get(last_line) {
            selected.push(take_chars(line, 0, selected_end(line, end.column)));
        }
        selected.join("\n")
    }

    pub fn word_selection(&self, lines: &[String], position: TextPosition) -> Option<Selection> {
        let line = lines.get(position.line)?;
        let characters = line.chars().collect::<Vec<_>>();
        let index = position.column.min(characters.len().saturating_sub(1));
        if characters.is_empty() || !is_word_character(characters[index]) {
            return None;
        }
        let mut start = index;
        let mut end = index;
        while start > 0 && is_word_character(characters[start - 1]) {
            start -= 1;
        }
        while end + 1 < characters.len() && is_word_character(characters[end + 1]) {
            end += 1;
        }
        Some(Selection {
            anchor: TextPosition {
                line: position.line,
                column: start,
            },
            focus: TextPosition {
                line: position.line,
                column: end,
            },
        })
    }

    pub fn line_selection(&self, lines: &[String], line: usize) -> Option<Selection> {
        let text = lines.get(line)?;
        Some(Selection {
            anchor: TextPosition { line, column: 0 },
            focus: TextPosition {
                line,
                column: char_count(text).saturating_sub(1),
            },
        })
    }
}

fn ordered(first: TextPosition, second: TextPosition) -> (TextPosition, TextPosition) {
    if (first.line, first.column) <= (second.line, second.column) {
        (first, second)
    } else {
        (second, first)
    }
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn selected_end(text: &str, inclusive_end: usize) -> usize {
    let mut character_index = 0;
    for grapheme in text.graphemes(true) {
        let end = character_index + grapheme.chars().count();
        if inclusive_end < end {
            return end;
        }
        character_index = end;
    }
    character_index
}

fn take_chars(text: &str, start: usize, end: usize) -> String {
    text.chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}

fn is_word_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_wrapped_and_wide_cells_back_to_source_text() {
        let lines = vec!["a界bc".to_owned()];
        let map = ScreenMap::new(&lines, 3);
        assert_eq!(map.row_count(), 2);
        assert_eq!(map.position_at(0, 1), TextPosition { line: 0, column: 1 });
        assert_eq!(map.position_at(0, 2), TextPosition { line: 0, column: 1 });
        let selection = Selection {
            anchor: map.position_at(0, 1),
            focus: map.position_at(1, 0),
        };
        assert_eq!(map.selected_text(&lines, selection), "界b");
    }

    #[test]
    fn selects_words_and_lines_without_terminal_state() {
        let lines = vec!["first line".to_owned(), "世界".to_owned()];
        let map = ScreenMap::new(&lines, 20);
        let word = map
            .word_selection(&lines, TextPosition { line: 0, column: 2 })
            .unwrap();
        assert_eq!(map.selected_text(&lines, word), "first");
        let line = map.line_selection(&lines, 1).unwrap();
        assert_eq!(map.selected_text(&lines, line), "世界");
    }

    #[test]
    fn maps_combining_and_zwj_emoji_as_complete_graphemes() {
        let lines = vec!["e\u{301}👨‍👩‍👧‍👦x".to_owned()];
        let map = ScreenMap::new(&lines, 4);
        let combining = Selection {
            anchor: map.position_at(0, 0),
            focus: map.position_at(0, 0),
        };
        assert_eq!(map.selected_text(&lines, combining), "e\u{301}");
        let emoji = Selection {
            anchor: map.position_at(0, 1),
            focus: map.position_at(0, 2),
        };
        assert_eq!(map.selected_text(&lines, emoji), "👨‍👩‍👧‍👦");
    }
}
