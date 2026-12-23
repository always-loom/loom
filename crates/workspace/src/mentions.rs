//! Rules for triggering and formatting workspace file mentions.

use nonius_platform::paths::{parse_quoted_path, parse_unquoted_path, quote_path};
use std::{ops::Range, path::PathBuf};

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
    if path
        .chars()
        .any(|ch| mention_delimiter(ch) || matches!(ch, '"' | '\''))
        || path.starts_with("skill:")
    {
        format!("@{} ", quote_path(path))
    } else {
        format!("@{path} ")
    }
}

fn mention_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | ';' | '!' | '?' | ')' | ']' | '}')
}

pub struct FileMention {
    pub path: PathBuf,
    pub span: Range<usize>,
}

pub fn file_mentions(text: &str) -> Vec<FileMention> {
    let mut mentions = Vec::new();
    let mut cursor = 0;
    while let Some(relative) = text[cursor..].find('@') {
        let start = cursor + relative;
        cursor = start + 1;
        if text[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        {
            continue;
        }
        let input = &text[cursor..];
        let (path, rest) = if input.starts_with(['"', '\'']) {
            let Some(parsed) = parse_quoted_path(input) else {
                continue;
            };
            parsed
        } else {
            parse_unquoted_path(input, mention_delimiter)
        };
        cursor = text.len() - rest.len();
        if !path.is_empty() && !input.starts_with("skill:") {
            mentions.push(FileMention {
                path: path.into(),
                span: start..cursor,
            });
        }
    }
    mentions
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

    #[test]
    fn formatted_mentions_round_trip_with_special_characters() {
        for path in [
            r#"docs/notes "July" [1]!.md"#,
            r#"docs/it's ready.md"#,
            "skill:pdf",
            r#"\\server\share\a b.txt"#,
            r#"docs/backslash \path\"#,
        ] {
            let input = format!("read {}please", format_file_mention(path));
            let mentions = file_mentions(&input);
            assert_eq!(mentions.len(), 1);
            assert_eq!(mentions[0].path, PathBuf::from(path));
            assert_eq!(&input[mentions[0].span.end..], " please");
        }
        assert_eq!(
            file_mentions(r#"read @docs/my\ file.md"#)[0].path,
            PathBuf::from("docs/my file.md")
        );
        assert!(file_mentions(r#"mail a@example.com or use @skill:pdf"#).is_empty());
    }
}
