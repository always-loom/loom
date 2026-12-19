//! Parse tasks, shell commands, and built-in slash commands.

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BuiltinCommand {
    Help,
    Clear,
    Exit,
    Undo,
    UndoConfirm,
    Rewind(Option<String>),
    RewindConfirm(String),
    Unknown(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputCommand {
    Task(String),
    ShellCommand(String),
    EmptyShellCommand,
    Builtin(BuiltinCommand),
    /// A custom slash command, expanded into the prompt that should run.
    Custom {
        name: String,
        args: String,
        prompt: String,
    },
    /// A registered tool invoked directly; `arguments` is an encoded JSON object.
    Tool {
        name: String,
        arguments: String,
    },
    /// A skill invoked directly; `prompt` is the skill body plus optional args.
    Skill {
        name: String,
        args: String,
        prompt: String,
    },
}

/// Names of every built-in slash command the commands crate parses, without
/// the leading slash.
pub const BUILTIN_COMMAND_NAMES: &[&str] = &["clear", "exit", "help", "quit", "rewind", "undo"];

/// Name and description for every built-in command, without a leading slash.
pub const BUILTIN_COMMANDS: &[(&str, &str)] = &[
    ("clear", "Clear the current transcript"),
    ("exit", "Exit the session"),
    ("help", "Show available commands and usage"),
    ("quit", "Exit the session"),
    ("rewind", "Restore a checkpoint, optionally by id"),
    ("undo", "Undo the last file change"),
];

pub fn parse_input(input: &str) -> InputCommand {
    let input = input.trim();
    if input.starts_with('/') {
        return InputCommand::Builtin(match input {
            "/help" => BuiltinCommand::Help,
            "/clear" => BuiltinCommand::Clear,
            "/undo" => BuiltinCommand::Undo,
            "/undo confirm" => BuiltinCommand::UndoConfirm,
            "/rewind" => BuiltinCommand::Rewind(None),
            "/exit" | "/quit" => BuiltinCommand::Exit,
            other => match other.strip_prefix("/rewind ") {
                Some(target) if target.trim_end().ends_with(" --confirm") => {
                    let target = target.trim_end().strip_suffix(" --confirm").unwrap().trim();
                    if target.is_empty() {
                        BuiltinCommand::Unknown(other.to_owned())
                    } else {
                        BuiltinCommand::RewindConfirm(target.to_owned())
                    }
                }
                Some(target) => BuiltinCommand::Rewind(Some(target.trim().to_owned())),
                None => BuiltinCommand::Unknown(other.to_owned()),
            },
        });
    }

    if let Some(command) = input.strip_prefix('!') {
        let command = command.trim();
        return if command.is_empty() {
            InputCommand::EmptyShellCommand
        } else {
            InputCommand::ShellCommand(command.to_owned())
        };
    }

    InputCommand::Task(input.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_descriptions_cover_every_name() {
        let names: Vec<&str> = BUILTIN_COMMANDS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, BUILTIN_COMMAND_NAMES);
        assert!(BUILTIN_COMMANDS
            .iter()
            .all(|(_, description)| !description.trim().is_empty()));
    }

    #[test]
    fn classifies_tasks_shell_commands_and_builtin_slash_commands() {
        assert_eq!(
            parse_input("  explain this  "),
            InputCommand::Task("explain this".into())
        );
        assert_eq!(
            parse_input("!cargo test"),
            InputCommand::ShellCommand("cargo test".into())
        );
        assert_eq!(parse_input("!  "), InputCommand::EmptyShellCommand);
        assert_eq!(
            parse_input("/quit"),
            InputCommand::Builtin(BuiltinCommand::Exit)
        );
        assert_eq!(
            parse_input("/undo"),
            InputCommand::Builtin(BuiltinCommand::Undo)
        );
        assert_eq!(
            parse_input("/undo confirm"),
            InputCommand::Builtin(BuiltinCommand::UndoConfirm)
        );
        assert_eq!(
            parse_input("/rewind"),
            InputCommand::Builtin(BuiltinCommand::Rewind(None))
        );
        assert_eq!(
            parse_input("/rewind 3"),
            InputCommand::Builtin(BuiltinCommand::Rewind(Some("3".into())))
        );
        assert_eq!(
            parse_input("/rewind   3  "),
            InputCommand::Builtin(BuiltinCommand::Rewind(Some("3".into())))
        );
        assert_eq!(
            parse_input("/rewind abc --confirm"),
            InputCommand::Builtin(BuiltinCommand::RewindConfirm("abc".into()))
        );
        assert_eq!(
            parse_input("/unknown"),
            InputCommand::Builtin(BuiltinCommand::Unknown("/unknown".into()))
        );
    }

    #[test]
    fn natural_language_requests_remain_agent_tasks() {
        for request in ["Please run df -h", "Scrape https://example.com"] {
            assert_eq!(parse_input(request), InputCommand::Task(request.to_owned()));
        }
    }
}
