//! Editor buffer for multiline input and caret navigation.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputBuffer {
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
}

impl InputBuffer {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            cursor_row: 0,
            cursor_col: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, row: usize) -> Option<&str> {
        self.lines.get(row).map(String::as_str)
    }

    pub fn cursor_row(&self) -> usize {
        self.cursor_row
    }

    pub fn cursor_col(&self) -> usize {
        self.cursor_col
    }

    pub fn char_before_cursor(&self) -> Option<char> {
        let line = &self.lines[self.cursor_row];
        let offset = byte_offset(line, self.cursor_col);
        line[..offset].chars().next_back()
    }

    pub fn set_text(&mut self, text: &str) {
        self.lines = text.split('\n').map(str::to_owned).collect();
        self.cursor_row = self.lines.len().saturating_sub(1);
        self.cursor_col = char_count(&self.lines[self.cursor_row]);
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.lines.push(String::new());
        self.cursor_row = 0;
        self.cursor_col = 0;
    }

    pub fn insert_char(&mut self, character: char) {
        if character == '\n' {
            self.insert_newline();
            return;
        }
        let line = &mut self.lines[self.cursor_row];
        let offset = byte_offset(line, self.cursor_col);
        line.insert(offset, character);
        self.cursor_col += 1;
    }

    pub fn insert_text(&mut self, text: &str) {
        for character in text.chars() {
            self.insert_char(character);
        }
    }

    pub fn replace_previous_char_with(&mut self, text: &str) -> bool {
        if self.cursor_col == 0 {
            return false;
        }
        self.cursor_col -= 1;
        let line = &mut self.lines[self.cursor_row];
        let offset = byte_offset(line, self.cursor_col);
        let end = byte_offset(line, self.cursor_col + 1);
        line.replace_range(offset..end, "");
        self.insert_text(text);
        true
    }

    pub fn insert_newline(&mut self) {
        let line = &mut self.lines[self.cursor_row];
        let offset = byte_offset(line, self.cursor_col);
        let remainder = line.split_off(offset);
        self.lines.insert(self.cursor_row + 1, remainder);
        self.cursor_row += 1;
        self.cursor_col = 0;
    }

    pub fn insert_indent(&mut self) {
        self.insert_text("    ");
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
            let line = &mut self.lines[self.cursor_row];
            let offset = byte_offset(line, self.cursor_col);
            let end = byte_offset(line, self.cursor_col + 1);
            line.replace_range(offset..end, "");
            return true;
        }
        if self.cursor_row == 0 {
            return false;
        }
        let current = self.lines.remove(self.cursor_row);
        self.cursor_row -= 1;
        self.cursor_col = char_count(&self.lines[self.cursor_row]);
        self.lines[self.cursor_row].push_str(&current);
        true
    }

    pub fn delete(&mut self) -> bool {
        let line_len = char_count(&self.lines[self.cursor_row]);
        if self.cursor_col < line_len {
            let line = &mut self.lines[self.cursor_row];
            let offset = byte_offset(line, self.cursor_col);
            let end = byte_offset(line, self.cursor_col + 1);
            line.replace_range(offset..end, "");
            return true;
        }
        if self.cursor_row + 1 >= self.lines.len() {
            return false;
        }
        let next = self.lines.remove(self.cursor_row + 1);
        self.lines[self.cursor_row].push_str(&next);
        true
    }

    pub fn move_left(&mut self) -> bool {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
            return true;
        }
        if self.cursor_row == 0 {
            return false;
        }
        self.cursor_row -= 1;
        self.cursor_col = char_count(&self.lines[self.cursor_row]);
        true
    }

    pub fn move_right(&mut self) -> bool {
        let line_len = char_count(&self.lines[self.cursor_row]);
        if self.cursor_col < line_len {
            self.cursor_col += 1;
            return true;
        }
        if self.cursor_row + 1 >= self.lines.len() {
            return false;
        }
        self.cursor_row += 1;
        self.cursor_col = 0;
        true
    }

    pub fn move_up(&mut self) -> bool {
        if self.cursor_row == 0 {
            return false;
        }
        self.cursor_row -= 1;
        self.cursor_col = self
            .cursor_col
            .min(char_count(&self.lines[self.cursor_row]));
        true
    }

    pub fn move_down(&mut self) -> bool {
        if self.cursor_row + 1 >= self.lines.len() {
            return false;
        }
        self.cursor_row += 1;
        self.cursor_col = self
            .cursor_col
            .min(char_count(&self.lines[self.cursor_row]));
        true
    }

    pub fn move_home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor_col = char_count(&self.lines[self.cursor_row]);
    }
}

impl Default for InputBuffer {
    fn default() -> Self {
        Self::new()
    }
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn byte_offset(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(offset, _)| offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_multiline_unicode_text_without_splitting_characters() {
        let mut input = InputBuffer::new();
        input.insert_text("hé");
        input.insert_newline();
        input.insert_text("世界");
        input.move_left();
        input.backspace();

        assert_eq!(input.text(), "hé\n界");
        assert_eq!(input.cursor_row(), 1);
        assert_eq!(input.cursor_col(), 0);
    }

    #[test]
    fn navigation_and_delete_join_lines_at_boundaries() {
        let mut input = InputBuffer::new();
        input.set_text("one\ntwo");
        input.move_home();
        assert!(input.backspace());
        assert_eq!(input.text(), "onetwo");
        assert_eq!(input.cursor_row(), 0);
        assert_eq!(input.cursor_col(), 3);
        input.move_home();
        assert!(input.delete());
        assert_eq!(input.text(), "netwo");
    }

    #[test]
    fn replaces_picker_trigger_with_selected_mention() {
        let mut input = InputBuffer::new();
        input.insert_text("open @");

        assert!(input.replace_previous_char_with("@src/main.rs "));
        assert_eq!(input.text(), "open @src/main.rs ");
    }
}
