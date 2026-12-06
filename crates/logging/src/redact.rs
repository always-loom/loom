//! Redaksi satu event lengkap agar secret yang terbagi antar-write tetap terdeteksi.
use loom_security::secrets::SecretScanner;
use std::io::{self, Write};

pub(crate) struct RedactedEvent<'a> {
    pub(crate) scanner: &'a SecretScanner,
    pub(crate) bytes: Vec<u8>,
}

impl Write for RedactedEvent<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        let event = std::mem::take(&mut self.bytes);
        if event.is_empty() {
            return Ok(());
        }
        let stderr = io::stderr();
        let mut writer = stderr.lock();
        writer.write_all(redact(self.scanner, &event))
    }
}

impl Drop for RedactedEvent<'_> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

fn redact<'a>(scanner: &SecretScanner, event: &'a [u8]) -> &'a [u8] {
    if scanner.contains_secret(&String::from_utf8_lossy(event)) {
        b"[loom] Event log disunting karena mengandung kredensial\n"
    } else {
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_patterns_and_known_secrets() {
        let scanner = SecretScanner::new()
            .unwrap()
            .with_known_secrets(["sample-runtime-key"]);
        for event in [
            b"INFO password=\"dummy-secret-123\"".as_slice(),
            b"INFO sample-runtime-key",
        ] {
            assert_eq!(
                redact(&scanner, event),
                b"[loom] Event log disunting karena mengandung kredensial\n"
            );
        }
        assert_eq!(redact(&scanner, b"INFO started"), b"INFO started");
    }
}
