//! Aturan sederhana untuk menolak perintah berisiko dan menandai sintaks ambigu.

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommandDecision {
    Allow,
    RequiresApproval(String),
    Deny(String),
}

#[derive(Clone, Debug)]
pub struct ExecPolicy {
    denied_programs: Vec<&'static str>,
}

impl Default for ExecPolicy {
    fn default() -> Self {
        Self {
            denied_programs: vec![
                "sudo",
                "su",
                "doas",
                "rm",
                "del",
                "erase",
                "rmdir",
                "rd",
                "mkfs",
                "fdisk",
                "diskpart",
                "format",
                "remove-item",
                "clear-disk",
                "format-volume",
                "shutdown",
                "stop-computer",
                "reboot",
                "restart-computer",
                "poweroff",
                "dd",
            ],
        }
    }
}

impl ExecPolicy {
    pub fn evaluate(&self, command: &str) -> CommandDecision {
        self.evaluate_nested(command, 0)
    }

    fn evaluate_nested(&self, command: &str, depth: usize) -> CommandDecision {
        if depth > 4 {
            return CommandDecision::RequiresApproval(
                "perintah shell bertingkat terlalu dalam untuk dianalisis".into(),
            );
        }
        if command.trim().is_empty() {
            return CommandDecision::Deny("perintah kosong".into());
        }
        let parsed = match parse_commands(command) {
            Ok(commands) => commands,
            Err(reason) => return CommandDecision::RequiresApproval(reason),
        };
        for tokens in parsed {
            if let Some((index, program)) = effective_program(&tokens) {
                let basename = program_name(program);
                let normalized = [".exe", ".cmd", ".bat", ".com"]
                    .iter()
                    .find_map(|extension| basename.strip_suffix(extension))
                    .unwrap_or(basename.as_str());
                if self.denied_programs.contains(&normalized) {
                    return CommandDecision::Deny(format!(
                        "perintah '{basename}' diblokir oleh execpolicy"
                    ));
                }
                if is_shell_interpreter(normalized) {
                    let Some(script) = inline_shell_script(normalized, &tokens[index + 1..]) else {
                        return CommandDecision::RequiresApproval(
                            "menjalankan file atau shell interaktif memerlukan approval".into(),
                        );
                    };
                    match self.evaluate_nested(script, depth + 1) {
                        CommandDecision::Deny(reason) => {
                            return CommandDecision::Deny(reason);
                        }
                        CommandDecision::RequiresApproval(reason) => {
                            return CommandDecision::RequiresApproval(reason);
                        }
                        CommandDecision::Allow => {}
                    }
                } else if is_script_interpreter(normalized) {
                    return CommandDecision::RequiresApproval(
                        "eksekusi melalui interpreter skrip memerlukan approval".into(),
                    );
                }
            }
        }
        CommandDecision::Allow
    }
}

fn effective_program(tokens: &[String]) -> Option<(usize, &str)> {
    let mut index = 0;
    while let Some(program) = tokens.get(index).map(String::as_str) {
        let name = program_name(program);
        let name = name
            .strip_suffix(".exe")
            .or_else(|| name.strip_suffix(".cmd"))
            .or_else(|| name.strip_suffix(".bat"))
            .or_else(|| name.strip_suffix(".com"))
            .unwrap_or(&name);
        if matches!(
            name,
            "env" | "command" | "nohup" | "time" | "exec" | "busybox" | "xargs"
        ) {
            index += 1;
            while tokens
                .get(index)
                .is_some_and(|argument| argument.starts_with('-') || argument.contains('='))
            {
                index += 1;
            }
        } else {
            return Some((index, program));
        }
    }
    None
}

fn program_name(program: &str) -> String {
    program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase()
}

fn is_shell_interpreter(program: &str) -> bool {
    matches!(
        program,
        "sh" | "bash" | "dash" | "zsh" | "fish" | "pwsh" | "powershell" | "cmd"
    )
}

fn is_script_interpreter(program: &str) -> bool {
    matches!(
        program,
        "python" | "python2" | "python3" | "node" | "deno" | "bun" | "ruby" | "perl"
    )
}

fn inline_shell_script<'a>(program: &str, args: &'a [String]) -> Option<&'a str> {
    let flag = |argument: &str| argument.to_ascii_lowercase();
    let command_index = args.iter().position(|argument| {
        let argument = flag(argument);
        match program {
            "cmd" => argument == "/c" || argument == "/k",
            "pwsh" | "powershell" => {
                matches!(argument.as_str(), "-c" | "-command" | "-command:")
            }
            _ => matches!(argument.as_str(), "-c" | "-lc" | "-cl"),
        }
    })?;
    args.get(command_index + 1).map(String::as_str)
}

fn parse_commands(command: &str) -> std::result::Result<Vec<Vec<String>>, String> {
    let mut commands = Vec::new();
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut ambiguous = false;

    let push_token = |tokens: &mut Vec<String>, token: &mut String| {
        if !token.is_empty() {
            tokens.push(std::mem::take(token));
        }
    };
    let push_command = |commands: &mut Vec<Vec<String>>, tokens: &mut Vec<String>| {
        if !tokens.is_empty() {
            commands.push(std::mem::take(tokens));
        }
    };

    let mut characters = command.chars().peekable();
    while let Some(character) = characters.next() {
        if escaped {
            token.push(character);
            escaped = false;
            continue;
        }
        if let Some(active_quote) = quote {
            if character == active_quote {
                quote = None;
            } else {
                token.push(character);
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '\\' => match characters.next() {
                Some(next) if next.is_whitespace() || ";|&(){}<>\"'".contains(next) => {
                    token.push(next);
                }
                Some(next) => {
                    token.push('\\');
                    token.push(next);
                }
                None => return Err("escape shell tidak lengkap".into()),
            },
            '$' | '`' | '%' | '!' => {
                ambiguous = true;
                token.push(character);
            }
            ';' | '|' | '&' | '\n' | '(' | ')' | '{' | '}' | '<' | '>' => {
                push_token(&mut tokens, &mut token);
                push_command(&mut commands, &mut tokens);
            }
            character if character.is_whitespace() => {
                push_token(&mut tokens, &mut token);
            }
            character => token.push(character),
        }
    }
    if escaped || quote.is_some() {
        return Err("kutip atau escape shell tidak lengkap".into());
    }
    push_token(&mut tokens, &mut token);
    push_command(&mut commands, &mut tokens);
    if ambiguous {
        return Err("ekspansi variabel atau command substitution memerlukan approval".into());
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_dangerous_commands_after_shell_separators_and_wrappers() {
        let policy = ExecPolicy::default();
        for command in [
            "rm -rf /tmp/data",
            "echo harmless; rm -rf /",
            "env FOO=bar sudo reboot",
            "echo ok | /usr/bin/dd if=/dev/zero",
            r"C:\Windows\System32\shutdown.exe /s",
            "Remove-Item -Recurse C:\\temp",
        ] {
            assert!(matches!(policy.evaluate(command), CommandDecision::Deny(_)));
        }
    }

    #[test]
    fn quoted_text_is_not_treated_as_a_command() {
        assert_eq!(
            ExecPolicy::default().evaluate("printf 'rm -rf /'"),
            CommandDecision::Allow
        );
    }

    #[test]
    fn ambiguous_syntax_requires_approval() {
        assert!(matches!(
            ExecPolicy::default().evaluate("echo $(whoami)"),
            CommandDecision::RequiresApproval(_)
        ));
        assert!(matches!(
            ExecPolicy::default().evaluate("echo 'unfinished"),
            CommandDecision::RequiresApproval(_)
        ));
        assert!(matches!(
            ExecPolicy::default().evaluate("& { Remove-Item -Recurse C:\\temp }"),
            CommandDecision::Deny(_)
        ));
    }

    #[test]
    fn nested_shell_commands_are_checked_and_script_interpreters_need_approval() {
        let policy = ExecPolicy::default();
        assert!(matches!(
            policy.evaluate("sh -c 'echo safe; rm -rf /'"),
            CommandDecision::Deny(_)
        ));
        assert!(matches!(
            policy.evaluate("powershell -Command 'Remove-Item C:\\temp'"),
            CommandDecision::Deny(_)
        ));
        assert!(matches!(
            policy.evaluate("python -c 'print(1)'"),
            CommandDecision::RequiresApproval(_)
        ));
    }
}
