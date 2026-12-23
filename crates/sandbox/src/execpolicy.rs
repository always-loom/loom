//! Simple rules for denying risky commands and flagging ambiguous syntax.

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
                "truncate",
                "shred",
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
                "nested shell command is too deep to analyze".into(),
            );
        }
        if command.trim().is_empty() {
            return CommandDecision::Deny("command is empty".into());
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
                        "command '{basename}' is blocked by execpolicy"
                    ));
                }
                if is_shell_interpreter(normalized) {
                    let Some(script) = inline_shell_script(normalized, &tokens[index + 1..]) else {
                        return CommandDecision::RequiresApproval(
                            "running a file or interactive shell requires approval".into(),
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
                        "execution through a script interpreter requires approval".into(),
                    );
                } else if let Some(reason) =
                    requires_approval_command(normalized, &tokens[index + 1..])
                {
                    return CommandDecision::RequiresApproval(reason);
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

fn requires_approval_command(program: &str, args: &[String]) -> Option<String> {
    if matches!(
        program,
        "chmod" | "chown" | "curl" | "wget" | "nice" | "timeout" | "strace"
    ) {
        return Some(format!("command '{program}' requires approval"));
    }
    if program == "find" && args.iter().any(|arg| arg == "-delete") {
        return Some("command 'find -delete' requires approval".into());
    }
    if program == "git" {
        if let Some(reset_pos) = args.iter().position(|arg| arg == "reset") {
            if args[reset_pos + 1..].iter().any(|arg| arg == "--hard") {
                return Some("command 'git reset --hard' requires approval".into());
            }
        }
    }
    None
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
    let mut script_index = command_index + 1;
    while args.get(script_index).is_some_and(|arg| arg == "--") {
        script_index += 1;
    }
    args.get(script_index).map(String::as_str)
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
            } else if active_quote == '"' && character == '\\' {
                match characters.next() {
                    Some(next) => token.push(next),
                    None => return Err("incomplete shell escape".into()),
                }
            } else {
                if active_quote == '"' && matches!(character, '$' | '`' | '%' | '!') {
                    ambiguous = true;
                }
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
                None => return Err("incomplete shell escape".into()),
            },
            '$' | '`' | '%' | '!' => {
                ambiguous = true;
                token.push(character);
            }
            '>' => {
                push_token(&mut tokens, &mut token);
                push_command(&mut commands, &mut tokens);
                let target = consume_redirect_target(&mut characters)?;
                if redirect_target_requires_approval(&target) {
                    return Err("shell redirection outside the workspace requires approval".into());
                }
            }
            ';' | '|' | '&' | '\n' | '(' | ')' | '{' | '}' | '<' => {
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
        return Err("incomplete shell quote or escape".into());
    }
    push_token(&mut tokens, &mut token);
    push_command(&mut commands, &mut tokens);
    if ambiguous {
        return Err(
            "variable expansion, command substitution, or shell redirection requires approval"
                .into(),
        );
    }
    Ok(commands)
}

fn consume_redirect_target(
    characters: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> std::result::Result<String, String> {
    let is_append = if characters.peek() == Some(&'>') {
        characters.next();
        true
    } else {
        false
    };
    let mut target = String::new();
    if !is_append && characters.peek() == Some(&'&') {
        target.push('&');
        characters.next();
    } else {
        while characters.peek().is_some_and(|ch| ch.is_whitespace()) {
            characters.next();
        }
    }
    let mut quote = None;
    let mut escaped = false;
    while let Some(&character) = characters.peek() {
        if escaped {
            target.push(character);
            escaped = false;
            characters.next();
            continue;
        }
        if let Some(active_quote) = quote {
            characters.next();
            if character == active_quote {
                quote = None;
            } else if active_quote == '"' && character == '\\' {
                match characters.next() {
                    Some(next) => target.push(next),
                    None => return Err("incomplete shell escape".into()),
                }
            } else {
                if active_quote == '"' && matches!(character, '$' | '`' | '%' | '!') {
                    return Err(
                        "variable expansion, command substitution, or shell redirection requires approval"
                            .into(),
                    );
                }
                target.push(character);
            }
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                characters.next();
            }
            '\\' => {
                characters.next();
                match characters.next() {
                    Some(next) if next.is_whitespace() || ";|&(){}<>\"'".contains(next) => {
                        target.push(next);
                    }
                    Some(next) => {
                        target.push('\\');
                        target.push(next);
                    }
                    None => return Err("incomplete shell escape".into()),
                }
            }
            '$' | '`' | '%' | '!' => {
                return Err(
                    "variable expansion, command substitution, or shell redirection requires approval"
                        .into(),
                );
            }
            ch if ch.is_whitespace() || ";|&(){}<>".contains(ch) => break,
            ch => {
                target.push(ch);
                characters.next();
            }
        }
    }
    if escaped || quote.is_some() {
        return Err("incomplete shell quote or escape".into());
    }
    Ok(target)
}

fn redirect_target_requires_approval(target: &str) -> bool {
    if target == "/dev/null" {
        return false;
    }
    if let Some(fd) = target.strip_prefix('&') {
        return fd.is_empty() || !fd.bytes().all(|byte| byte.is_ascii_digit());
    }
    if target.is_empty()
        || target.starts_with('/')
        || target.starts_with('\\')
        || target.starts_with('~')
    {
        return true;
    }
    let bytes = target.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    target.split(['/', '\\']).any(|component| component == "..")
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

    #[test]
    fn double_quoted_substitutions_require_approval() {
        let policy = ExecPolicy::default();
        assert!(matches!(
            policy.evaluate(r#"echo "$(rm -rf /)""#),
            CommandDecision::RequiresApproval(_)
        ));
        assert!(matches!(
            policy.evaluate(r#"echo "`rm -rf /`""#),
            CommandDecision::RequiresApproval(_)
        ));
        assert!(matches!(
            policy.evaluate(r#"echo "hello %PATH%""#),
            CommandDecision::RequiresApproval(_)
        ));
        assert!(matches!(
            policy.evaluate(r#"echo "hello !var!""#),
            CommandDecision::RequiresApproval(_)
        ));
    }

    #[test]
    fn shell_c_after_double_dash_is_evaluated() {
        assert!(matches!(
            ExecPolicy::default().evaluate("bash -c -- 'rm -rf /'"),
            CommandDecision::Deny(_)
        ));
    }

    #[test]
    fn allows_everyday_dev_commands_and_workspace_redirections() {
        let policy = ExecPolicy::default();
        for command in [
            "echo hi > out.txt",
            "echo hi >> out.txt",
            "mv a b",
            "cp a b",
            "awk '{print}'",
            "sed -i s/a/b/ f",
            "make",
            "cargo test",
        ] {
            assert_eq!(
                policy.evaluate(command),
                CommandDecision::Allow,
                "expected Allow for: {command}"
            );
        }
    }

    #[test]
    fn requires_approval_for_risky_commands_wrappers_and_redirections() {
        let policy = ExecPolicy::default();
        for command in [
            "echo hi > /etc/x",
            "echo hi >> /etc/x",
            "echo hi > ../x",
            "echo hi > ~/x",
            r"echo hi > C:\temp\x",
            "curl https://x",
            "wget https://x",
            "chmod 777 a",
            "chown root a",
            "find . -delete",
            "git reset --hard",
            "nice true",
            "timeout 5 true",
            "strace true",
        ] {
            assert!(
                matches!(
                    policy.evaluate(command),
                    CommandDecision::RequiresApproval(_)
                ),
                "expected RequiresApproval for: {command}"
            );
        }
    }

    #[test]
    fn denies_destructive_file_commands() {
        let policy = ExecPolicy::default();
        for command in ["shred a", "truncate -s 0 a"] {
            assert!(
                matches!(policy.evaluate(command), CommandDecision::Deny(_)),
                "expected Deny for: {command}"
            );
        }
    }

    #[test]
    fn allows_fd_dup_and_dev_null_redirections() {
        let policy = ExecPolicy::default();
        for command in [
            "cargo test 2>&1",
            "echo hi >&1",
            "echo hi >&2",
            "echo hi 1>&2",
            "echo hi > /dev/null",
            "ls >> /dev/null",
        ] {
            assert_eq!(
                policy.evaluate(command),
                CommandDecision::Allow,
                "expected Allow for: {command}"
            );
        }
        for command in [
            "echo hi > /etc/x",
            "echo hi > ../x",
            "echo hi >&/etc/x",
            "echo hi >&file",
        ] {
            assert!(
                matches!(
                    policy.evaluate(command),
                    CommandDecision::RequiresApproval(_)
                ),
                "expected RequiresApproval for: {command}"
            );
        }
    }
}
