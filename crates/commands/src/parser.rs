//! Parse `/name args` invocations and expand placeholders in command bodies.

/// A slash command invocation: the name after `/` and the raw arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub name: String,
    pub args: String,
}

/// Parse an invocation such as `/review src/main.rs`.
///
/// Returns `None` when the input is not a slash invocation.
pub fn parse_invocation(input: &str) -> Option<Invocation> {
    let input = input.trim();
    let rest = input.strip_prefix('/')?;
    let (name, args) = match rest.find(char::is_whitespace) {
        Some(index) => (&rest[..index], rest[index..].trim()),
        None => (rest, ""),
    };
    if name.is_empty() {
        return None;
    }
    Some(Invocation {
        name: name.to_owned(),
        args: args.to_owned(),
    })
}

/// Replace `$ARGUMENTS`, `${ARGUMENTS}`, and `$1`..`$9` in a command body.
///
/// Unknown placeholders are left untouched. Positional arguments are split on
/// whitespace, matching the simple contract of the frontmatter hint.
pub fn expand_arguments(template: &str, args: &str) -> String {
    let positional: Vec<&str> = args.split_whitespace().collect();
    let template: Vec<char> = template.chars().collect();
    let mut result = String::with_capacity(template.len());
    let mut index = 0;
    while index < template.len() {
        if template[index] == '$' {
            if let Some((end, replacement)) = placeholder(&template[index..], &positional, args) {
                result.push_str(&replacement);
                index += end;
                continue;
            }
        }
        result.push(template[index]);
        index += 1;
    }
    result
}

fn placeholder(rest: &[char], positional: &[&str], args: &str) -> Option<(usize, String)> {
    if starts_with(rest, "${ARGUMENTS}") {
        return Some((12, args.to_string()));
    }
    if starts_with(rest, "$ARGUMENTS") {
        return Some((10, args.to_string()));
    }
    let digit = rest.get(1).copied()?;
    if !digit.is_ascii_digit() || rest.get(2).is_some_and(char::is_ascii_digit) {
        return None;
    }
    if digit == '0' {
        return None;
    }
    let position = (digit as u8 - b'0') as usize;
    let value = positional.get(position - 1).copied().unwrap_or("");
    Some((2, value.to_string()))
}

fn starts_with(text: &[char], needle: &str) -> bool {
    let needle: Vec<char> = needle.chars().collect();
    text.len() >= needle.len() && text[..needle.len()] == needle[..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_name_and_arguments() {
        assert_eq!(
            parse_invocation("/review src/main.rs --fast"),
            Some(Invocation {
                name: "review".into(),
                args: "src/main.rs --fast".into(),
            })
        );
        assert_eq!(
            parse_invocation("  /clean  "),
            Some(Invocation {
                name: "clean".into(),
                args: "".into(),
            })
        );
        assert_eq!(parse_invocation("review"), None);
        assert_eq!(parse_invocation("/"), None);
    }

    #[test]
    fn expands_arguments_and_positionals() {
        assert_eq!(
            expand_arguments("Review $ARGUMENTS", "src/main.rs"),
            "Review src/main.rs"
        );
        assert_eq!(
            expand_arguments("Fix $1 in $2", "src main.rs"),
            "Fix src in main.rs"
        );
        assert_eq!(expand_arguments("${ARGUMENTS}: $3", "a b c"), "a b c: c");
        assert_eq!(expand_arguments("$10", "x"), "$10");
        assert_eq!(expand_arguments("$0", "x"), "$0");
        assert_eq!(expand_arguments("no placeholders", "x"), "no placeholders");
    }
}
