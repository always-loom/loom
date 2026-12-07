//! Rules for triggering and formatting workspace file mentions.

pub fn should_open_file_picker(previous: Option<char>) -> bool {
    previous.is_none_or(|character| {
        character.is_whitespace() || matches!(character, '(' | '[' | '{' | ':' | ',')
    })
}

pub fn format_file_mention(path: &str) -> String {
    format!("@{path} ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_triggers_at_word_boundaries_but_not_in_email_addresses() {
        assert!(should_open_file_picker(None));
        assert!(should_open_file_picker(Some(' ')));
        assert!(should_open_file_picker(Some('(')));
        assert!(!should_open_file_picker(Some('a')));
    }

    #[test]
    fn formats_selected_path_as_a_file_mention() {
        assert_eq!(format_file_mention("src/main.rs"), "@src/main.rs ");
    }
}
