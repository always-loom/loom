//! Custom slash commands stored as Markdown files with a small frontmatter.
//!
//! A command file is named `<name>.md`. Its frontmatter declares a
//! `description` and an optional `argument-hint`; the body is the prompt sent
//! to the agent. `$ARGUMENTS` and `$1`..`$9` are replaced with the invocation
//! arguments when the command is run.

use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// Maximum size of a command file, in bytes.
pub const MAX_COMMAND_FILE_BYTES: u64 = 256 * 1024;
/// Maximum characters in a command name.
pub const MAX_NAME_CHARS: usize = 64;
/// Maximum characters in a description.
pub const MAX_DESCRIPTION_CHARS: usize = 1024;
/// Maximum characters in an argument hint.
pub const MAX_ARGUMENT_HINT_CHARS: usize = 128;

/// A custom slash command loaded from a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub body: String,
    pub path: PathBuf,
}

/// Provenance of a command root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSource {
    /// Installed under the user data directory (`~/.nonius/commands`).
    Global,
    /// Kept in the project (`.nonius/commands`).
    Project,
    /// Shipped by a plugin.
    Plugin,
}

/// A scan root and where it lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRoot {
    pub path: PathBuf,
    pub source: CommandSource,
}

impl CommandRoot {
    pub fn global(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: CommandSource::Global,
        }
    }

    pub fn project(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: CommandSource::Project,
        }
    }

    /// Root of commands shipped by a plugin.
    pub fn plugin(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            source: CommandSource::Plugin,
        }
    }
}

/// A command file that could not be loaded. It is skipped, not fatal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandWarning {
    pub path: PathBuf,
    pub message: String,
}

/// Errors returned while loading or parsing commands.
#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("invalid command at {}: {message}", path.display())]
    Invalid { path: PathBuf, message: String },
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "command file is too large: {size} bytes (limit {limit})",
        limit = MAX_COMMAND_FILE_BYTES
    )]
    TooLarge { path: PathBuf, size: u64 },
}

/// Parse one command Markdown file. The name comes from the file stem.
pub fn parse_command_file(path: &Path, text: &str) -> Result<CustomCommand, CommandError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n");
    let mut lines = normalized.split_inclusive('\n');
    let opening = lines
        .next()
        .ok_or_else(|| invalid(path, "missing frontmatter"))?;
    if opening.strip_suffix('\n').unwrap_or(opening) != "---" {
        return Err(invalid(path, "missing '---' frontmatter opening"));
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
        return Err(invalid(path, "missing '---' frontmatter closing delimiter"));
    }

    let (description, argument_hint) = parse_yaml(&yaml)?;
    let body = body.trim();
    if body.is_empty() {
        return Err(invalid(path, "command body is empty"));
    }

    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid(path, "file name is not valid UTF-8"))?;
    if let Err(message) = validate_name(name) {
        return Err(invalid(path, &message));
    }
    if let Some(hint) = &argument_hint {
        if let Err(message) = validate_argument_hint(hint) {
            return Err(invalid(path, &message));
        }
    }

    Ok(CustomCommand {
        name: name.to_owned(),
        description,
        argument_hint,
        body: body.to_string(),
        path: path.to_path_buf(),
    })
}

fn invalid(path: &Path, message: &str) -> CommandError {
    CommandError::Invalid {
        path: path.to_path_buf(),
        message: message.to_string(),
    }
}

fn frontmatter_error(message: String) -> CommandError {
    CommandError::Invalid {
        path: PathBuf::from("<frontmatter>"),
        message,
    }
}

fn parse_yaml(yaml: &str) -> Result<(String, Option<String>), CommandError> {
    let mut description = None;
    let mut argument_hint = None;

    for (index, raw) in yaml.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, raw_value) = line.split_once(':').ok_or_else(|| {
            frontmatter_error(format!("line {}: expected 'key: value'", index + 1))
        })?;
        let key = key.trim();
        let value = raw_value.trim();
        if !matches!(key, "description" | "argument-hint") {
            return Err(frontmatter_error(format!(
                "line {}: unknown field '{key}'",
                index + 1
            )));
        }
        let already_set = match key {
            "description" => description.is_some(),
            _ => argument_hint.is_some(),
        };
        if already_set {
            return Err(frontmatter_error(format!(
                "line {}: duplicate field '{key}'",
                index + 1
            )));
        }
        let value = parse_scalar(key, value)
            .map_err(|message| frontmatter_error(format!("line {}: {message}", index + 1)))?;
        match key {
            "description" => description = Some(value),
            _ => argument_hint = Some(value),
        }
    }

    let description = description
        .ok_or_else(|| frontmatter_error("missing required field 'description'".to_string()))?;
    Ok((description, argument_hint))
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
    let value = value.split(" #").next().unwrap_or(value).trim_end().trim();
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

fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("command name must not be empty".to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "command name must be at most {MAX_NAME_CHARS} characters"
        ));
    }
    if name
        .chars()
        .any(|character| character.is_whitespace() || matches!(character, '/' | '\\' | '\0'))
    {
        return Err("command name must not contain whitespace or path separators".to_string());
    }
    Ok(())
}

fn validate_argument_hint(hint: &str) -> Result<(), String> {
    if hint.chars().count() > MAX_ARGUMENT_HINT_CHARS {
        return Err(format!(
            "field 'argument-hint' must be at most {MAX_ARGUMENT_HINT_CHARS} characters"
        ));
    }
    if hint.chars().any(|character| character.is_control()) {
        return Err("field 'argument-hint' must not contain control characters".to_string());
    }
    Ok(())
}

/// A deterministic index of custom slash commands, keyed by exact name.
#[derive(Debug, Clone, Default)]
pub struct CommandIndex {
    commands: BTreeMap<String, CustomCommand>,
    warnings: Vec<CommandWarning>,
}

impl CommandIndex {
    /// Scan every root in order. Later roots override earlier entries with the same name.
    ///
    /// Missing roots are empty; unreadable roots are errors. A malformed command
    /// file is recorded as a warning and skipped.
    pub fn load(roots: &[CommandRoot]) -> Result<Self, CommandError> {
        let mut commands = BTreeMap::new();
        let mut warnings = Vec::new();

        for root in roots {
            let entries = match fs::read_dir(&root.path) {
                Ok(entries) => entries,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(source) => {
                    return Err(CommandError::Read {
                        path: root.path.clone(),
                        source,
                    })
                }
            };

            let mut paths = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|source| CommandError::Read {
                    path: root.path.clone(),
                    source,
                })?;
                let file_type = entry.file_type().map_err(|source| CommandError::Read {
                    path: root.path.clone(),
                    source,
                })?;
                if !file_type.is_file() {
                    continue;
                }
                if entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    != Some("md")
                {
                    continue;
                }
                paths.push(entry.path());
            }
            paths.sort();

            for path in paths {
                let text = match fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(source) => {
                        warnings.push(CommandWarning {
                            path,
                            message: format!("could not read: {source}"),
                        });
                        continue;
                    }
                };
                if text.len() > MAX_COMMAND_FILE_BYTES as usize {
                    warnings.push(CommandWarning {
                        path,
                        message: format!(
                            "command file is too large (limit {MAX_COMMAND_FILE_BYTES} bytes)"
                        ),
                    });
                    continue;
                }
                match parse_command_file(&path, &text) {
                    Ok(command) => {
                        commands.insert(command.name.clone(), command);
                    }
                    Err(error) => warnings.push(CommandWarning {
                        path,
                        message: error.to_string(),
                    }),
                }
            }
        }

        Ok(Self { commands, warnings })
    }

    /// Look up a command by name (the part after `/`).
    pub fn get(&self, name: &str) -> Option<&CustomCommand> {
        self.commands.get(name)
    }

    /// Command names in deterministic order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.commands.keys().map(String::as_str)
    }

    /// Warnings for files that were skipped.
    pub fn warnings(&self) -> &[CommandWarning] {
        &self.warnings
    }

    /// Number of loaded commands.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// True when no commands were loaded.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Render the command list for the terminal.
    pub fn render_list(&self) -> String {
        if self.commands.is_empty() {
            return "No custom slash commands found. Add a Markdown file to ~/.nonius/commands or .nonius/commands.".to_string();
        }
        let width = self
            .commands
            .values()
            .map(|command| command.name.chars().count())
            .max()
            .unwrap_or(0)
            .max(4);
        let mut lines = vec![format!("Custom slash commands ({}):", self.commands.len())];
        for command in self.commands.values() {
            let hint = command
                .argument_hint
                .as_deref()
                .map(|hint| format!(" ({hint})"))
                .unwrap_or_default();
            lines.push(format!(
                "  /{:<width$}  {}{hint}",
                command.name,
                command.description,
                width = width
            ));
        }
        lines.push(String::new());
        lines.push(
            "Project commands in .nonius/commands override global commands with the same name."
                .to_string(),
        );
        lines.join("\n")
    }
}

#[cfg(test)]
struct TempDir(PathBuf);

#[cfg(test)]
impl TempDir {
    fn new(prefix: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "nonius-commands-{prefix}-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_command(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(format!("{name}.md"));
        fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn parses_description_hint_and_body() {
        let temp = TempDir::new("parse");
        let path = write_command(
            temp.path(),
            "review",
            "---\ndescription: Review changes\nargument-hint: \"[file]\"\n---\nReview $ARGUMENTS now.\n",
        );
        let command = parse_command_file(&path, &fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(command.name, "review");
        assert_eq!(command.description, "Review changes");
        assert_eq!(command.argument_hint.as_deref(), Some("[file]"));
        assert_eq!(command.body, "Review $ARGUMENTS now.");
    }

    #[test]
    fn requires_description_and_body() {
        let temp = TempDir::new("empty-body");
        let path = write_command(
            temp.path(),
            "broken",
            "---\ndescription: Missing body\n---\n   \n",
        );
        assert!(parse_command_file(&path, &fs::read_to_string(&path).unwrap()).is_err());
    }

    #[test]
    fn rejects_unknown_and_duplicate_fields() {
        let temp = TempDir::new("bad-fields");
        for (name, body) in [
            ("unknown", "---\nextra: x\ndescription: d\n---\nBody\n"),
            (
                "duplicate",
                "---\ndescription: a\ndescription: b\n---\nBody\n",
            ),
        ] {
            let path = write_command(temp.path(), name, body);
            assert!(parse_command_file(&path, body).is_err());
        }
    }

    #[test]
    fn loads_project_over_global_and_collects_warnings() {
        let temp = TempDir::new("load");
        let global = temp.path().join("global");
        let project = temp.path().join("project");
        fs::create_dir_all(&global).unwrap();
        fs::create_dir_all(&project).unwrap();
        write_command(
            &global,
            "same",
            "---\ndescription: global\n---\nGlobal body.\n",
        );
        write_command(
            &global,
            "extra",
            "---\ndescription: extra\n---\nExtra body.\n",
        );
        write_command(
            &project,
            "same",
            "---\ndescription: project\n---\nProject body.\n",
        );
        write_command(&project, "bad", "not a command\n");

        let roots = [CommandRoot::global(&global), CommandRoot::project(&project)];
        let index = CommandIndex::load(&roots).unwrap();
        assert_eq!(index.len(), 2);
        assert_eq!(index.get("same").unwrap().description, "project");
        assert_eq!(index.warnings().len(), 1);
        assert!(index.render_list().contains("/same"));
    }
}
