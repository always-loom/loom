//! Read UTF-8 prompts in headless mode.
use nonius_protocol::{NoniusError, Result};
use std::io::{self, IsTerminal, Read};

const MAX_INPUT_BYTES: usize = 1024 * 1024;

pub(crate) fn task_from_stdin() -> Result<String> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err(NoniusError::Config(
            "use a pipe or redirect a file with --stdin".into(),
        ));
    }
    read_task(stdin.lock())
}

fn read_task(reader: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_INPUT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            NoniusError::Config(format!("failed to read the prompt from stdin: {error}"))
        })?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(NoniusError::Config("the stdin prompt exceeds 1 MiB".into()));
    }
    String::from_utf8(bytes)
        .map_err(|_| NoniusError::Config("stdin must contain UTF-8 text".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_multiline_text_and_rejects_invalid_or_oversized_input() {
        assert_eq!(
            read_task("first line\nsecond line\n".as_bytes()).unwrap(),
            "first line\nsecond line\n"
        );
        assert!(read_task([255].as_slice()).is_err());
        assert!(read_task(io::repeat(b'a').take((MAX_INPUT_BYTES + 1) as u64)).is_err());
    }
}
