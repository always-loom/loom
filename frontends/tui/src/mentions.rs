//! Apply file picker selections at the TUI editor caret.

use crate::input::InputBuffer;

pub fn insert_file_mention(input: &mut InputBuffer, mention: &str) -> bool {
    input.replace_previous_char_with(mention)
}
