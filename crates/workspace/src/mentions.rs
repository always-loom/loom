//! Rules for triggering and formatting workspace file mentions.

pub fn should_open_file_picker(previous: Option<char>) -> bool {
    previous.is_none_or(|character| {
        character.is_whitespace() || matches!(character, '(' | '[' | '{' | ':' | ',')
    })
}

/// A slash command only opens the command picker at the start of the input or
/// after whitespace, so a slash inside a path or token does not trigger it.
pub fn should_open_command_picker(previous: Option<char>) -> bool {
    previous.is_none_or(|character| character.is_whitespace())
}

pub fn format_file_mention(path: &str) -> String {
    if path.chars().any(char::is_whitespace) || path.contains('"') {
        format!("@\"{}\" ", path.replace('"', "\\\""))
    } else {
        format!("@{path} ")
    }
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
    fn command_picker_only_opens_at_start_or_after_whitespace() {
        assert!(should_open_command_picker(None));
        assert!(should_open_command_picker(Some(' ')));
        assert!(should_open_command_picker(Some('\t')));
        assert!(!should_open_command_picker(Some('x')));
        assert!(!should_open_command_picker(Some('.')));
        assert!(!should_open_command_picker(Some('(')));
    }

    #[test]
    fn formats_selected_path_as_a_file_mention() {
        assert_eq!(format_file_mention("src/main.rs"), "@src/main.rs ");
        assert_eq!(
            format_file_mention("configs/my custom.configx"),
            "@\"configs/my custom.configx\" "
        );
    }
}
