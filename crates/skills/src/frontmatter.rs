//! Parse the simple YAML frontmatter used by `SKILL.md`.
//!
//! The format is intentionally small: scalar `key: value` fields only. A full YAML parser would
//! accept constructs that skills do not need and would make malformed files harder to explain.

/// Maximum characters in a skill name.
pub const MAX_NAME_CHARS: usize = 128;
/// Maximum characters in a skill description.
pub const MAX_DESCRIPTION_CHARS: usize = 1024;

/// Metadata from the frontmatter of a `SKILL.md` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmatter {
    pub name: String,
    pub description: String,
    pub disable_model_invocation: bool,
}

/// Parse `SKILL.md` frontmatter and return the metadata plus the instruction body.
///
/// The body is trimmed of surrounding whitespace and must not be empty. Line endings are
/// normalized to `\n`; the body otherwise keeps its content.
pub fn parse_frontmatter(text: &str) -> Result<(Frontmatter, String), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n");
    let mut lines = normalized.split_inclusive('\n');
    let opening = lines.next().ok_or("missing frontmatter")?;
    if opening.strip_suffix('\n').unwrap_or(opening) != "---" {
        return Err("missing '---' frontmatter opening".to_string());
    }

    let mut yaml = String::new();
    let mut body = String::new();
    let mut in_yaml = true;
    for line in lines {
        if in_yaml && line.strip_suffix('\n').unwrap_or(line) == "---" {
            in_yaml = false;
            continue;
        }
        if in_yaml {
            yaml.push_str(line);
        } else {
            body.push_str(line);
        }
    }
    if in_yaml {
        return Err("missing '---' frontmatter closing delimiter".to_string());
    }

    let frontmatter = parse_yaml(&yaml)?;
    let body = body.trim();
    if body.is_empty() {
        return Err("skill body is empty".to_string());
    }
    Ok((frontmatter, body.to_string()))
}

fn parse_yaml(yaml: &str) -> Result<Frontmatter, String> {
    let mut name = None;
    let mut description = None;
    let mut disabled = None;

    for (index, raw) in yaml.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, raw_value) = line
            .split_once(':')
            .ok_or_else(|| format!("line {}: expected 'key: value'", index + 1))?;
        let key = key.trim();
        let value = raw_value.trim();
        if key.is_empty() {
            return Err(format!("line {}: empty field name", index + 1));
        }
        if !matches!(key, "name" | "description" | "disable-model-invocation") {
            return Err(format!("line {}: unknown field '{key}'", index + 1));
        }

        let already_set = match key {
            "name" => name.is_some(),
            "description" => description.is_some(),
            _ => disabled.is_some(),
        };
        if already_set {
            return Err(format!("line {}: duplicate field '{key}'", index + 1));
        }

        let value = parse_scalar(key, value)?;
        match key {
            "name" => {
                validate_name(&value)?;
                name = Some(value);
            }
            "description" => {
                validate_description(&value)?;
                description = Some(value);
            }
            _ => disabled = Some(parse_bool(key, &value)?),
        }
    }

    Ok(Frontmatter {
        name: name.ok_or("missing required field 'name'")?,
        description: description.ok_or("missing required field 'description'")?,
        disable_model_invocation: disabled.unwrap_or(false),
    })
}

fn parse_scalar(key: &str, value: &str) -> Result<String, String> {
    if value.is_empty() || value.starts_with('#') {
        return Err(format!("field '{key}' must not be empty"));
    }

    if value.starts_with('"') {
        let (inner, rest) = take_double_quoted(value)
            .ok_or_else(|| format!("field '{key}' has an invalid double-quoted string"))?;
        ensure_trailing_comment(key, rest)?;
        return Ok(inner);
    }
    if value.starts_with('\'') {
        let (inner, rest) = take_single_quoted(value)
            .ok_or_else(|| format!("field '{key}' has an invalid single-quoted string"))?;
        ensure_trailing_comment(key, rest)?;
        return Ok(inner);
    }

    if matches!(
        value.as_bytes()[0],
        b'[' | b'{' | b'|' | b'>' | b'&' | b'*' | b'!' | b'%' | b'@' | b'`'
    ) {
        return Err(format!(
            "field '{key}' must be a simple scalar string; complex or multi-line YAML is not supported"
        ));
    }

    let value = match value.find(" #") {
        Some(index) => value[..index].trim_end(),
        None => value,
    }
    .trim();
    if value.is_empty() {
        return Err(format!("field '{key}' must not be empty"));
    }
    Ok(value.to_string())
}

fn take_double_quoted(value: &str) -> Option<(String, &str)> {
    let rest = value.strip_prefix('"')?;
    let mut result = String::new();
    let mut characters = rest.char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => return Some((result, &rest[index + 1..])),
            '\\' => match characters.next()?.1 {
                '"' => result.push('"'),
                '\\' => result.push('\\'),
                'n' => result.push('\n'),
                't' => result.push('\t'),
                'r' => result.push('\r'),
                _ => return None,
            },
            _ => result.push(character),
        }
    }
    None
}

fn take_single_quoted(value: &str) -> Option<(String, &str)> {
    let rest = value.strip_prefix('\'')?;
    let mut result = String::new();
    let mut characters = rest.char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        match character {
            '\'' => {
                if matches!(characters.peek(), Some((_, '\''))) {
                    characters.next();
                    result.push('\'');
                } else {
                    return Some((result, &rest[index + 1..]));
                }
            }
            _ => result.push(character),
        }
    }
    None
}

fn ensure_trailing_comment(key: &str, rest: &str) -> Result<(), String> {
    let rest = rest.trim();
    if rest.is_empty() || rest.starts_with('#') {
        Ok(())
    } else {
        Err(format!(
            "field '{key}' has unexpected text after the quoted string"
        ))
    }
}

fn parse_bool(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("field '{key}' must be 'true' or 'false'")),
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("field 'name' must not be empty".to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "field 'name' must be at most {MAX_NAME_CHARS} characters"
        ));
    }
    if name
        .chars()
        .any(|character| character.is_whitespace() || matches!(character, '/' | '\\' | '\0'))
    {
        return Err("field 'name' must not contain whitespace or path separators".to_string());
    }
    Ok(())
}

fn validate_description(description: &str) -> Result<(), String> {
    if description.is_empty() {
        return Err("field 'description' must not be empty".to_string());
    }
    if description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "field 'description' must be at most {MAX_DESCRIPTION_CHARS} characters"
        ));
    }
    if description.chars().any(|character| character.is_control()) {
        return Err("field 'description' must not contain control characters".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_metadata_and_body() {
        let (frontmatter, body) = parse_frontmatter(
            "---\nname: summarize\ndescription: Summarize the code clearly.\n---\n\nInstructions\nbody\n",
        )
        .unwrap();

        assert_eq!(frontmatter.name, "summarize");
        assert_eq!(frontmatter.description, "Summarize the code clearly.");
        assert!(!frontmatter.disable_model_invocation);
        assert_eq!(body, "Instructions\nbody");
    }

    #[test]
    fn parses_quoted_values_comments_and_crlf() {
        let (frontmatter, body) = parse_frontmatter(
            "---\r\n\
             name: 'example'\r\n\
             description: \"Has: colon # retained\" # comment\r\n\
             disable-model-invocation: true\r\n\
             ---\r\n\
             Body # not a comment.\r\n",
        )
        .unwrap();

        assert_eq!(frontmatter.name, "example");
        assert_eq!(frontmatter.description, "Has: colon # retained");
        assert!(frontmatter.disable_model_invocation);
        assert_eq!(body, "Body # not a comment.");
    }

    #[test]
    fn supports_escaped_double_quotes() {
        let (frontmatter, _) =
            parse_frontmatter("---\nname: a\ndescription: \"say \\\"hi\\\" now\"\n---\n\nBody\n")
                .unwrap();
        assert_eq!(frontmatter.description, "say \"hi\" now");
    }

    #[test]
    fn rejects_missing_opening_or_closing_delimiter() {
        assert!(parse_frontmatter("name: a\ndescription: b\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\nname: a\ndescription: b\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\n---\n\nBody\n").is_err());
    }

    #[test]
    fn rejects_missing_required_unknown_and_duplicate_fields() {
        assert!(parse_frontmatter("---\nname: a\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\ndescription: b\n---\n\nBody\n").is_err());
        assert!(
            parse_frontmatter("---\nname: a\ndescription: b\nextra: x\n---\n\nBody\n").is_err()
        );
        assert!(parse_frontmatter("---\nname: a\nname: b\ndescription: c\n---\n\nBody\n").is_err());
    }

    #[test]
    fn rejects_invalid_names_descriptions_and_empty_body() {
        assert!(parse_frontmatter("---\nname: has space\ndescription: d\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\nname: a/b\ndescription: d\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\nname: a\ndescription: \"\"\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\nname: a\ndescription: d\n---\n\n   \n").is_err());
        assert!(parse_frontmatter("---\nname: a\ndescription: d\n---\n").is_err());
    }

    #[test]
    fn rejects_complex_values_and_invalid_booleans() {
        assert!(parse_frontmatter("---\nname: a\ndescription: [a, b]\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter("---\nname: a\ndescription: |\n  line\n---\n\nBody\n").is_err());
        assert!(parse_frontmatter(
            "---\nname: a\ndescription: b\ndisable-model-invocation: yes\n---\n\nBody\n"
        )
        .is_err());
    }
}
