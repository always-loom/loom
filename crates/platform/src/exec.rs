//! Resolusi executable dengan `Os` eksplisit agar aturan Windows dapat diuji di Linux.

use crate::os::Os;
use std::{
    fs,
    path::{Path, PathBuf},
};

const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// Cari command menjadi executable yang ada.
///
/// Command yang memuat pemisah path diselesaikan terhadap `base` bila relatif. Command tanpa
/// pemisah dicari di `PATH`. Di Windows, `PATHEXT` dan pencocokan nama file tanpa peka huruf
/// besar/kecil diterapkan.
pub fn resolve_executable(
    os: Os,
    path_env: Option<&str>,
    pathext: Option<&str>,
    command: &str,
    base: &Path,
) -> Option<PathBuf> {
    if command.is_empty() {
        return None;
    }

    let has_separator = command.contains('/') || command.contains('\\');
    if has_separator {
        let candidate = if is_absolute(os, command) {
            PathBuf::from(command)
        } else {
            base.join(command)
        };
        return resolve_candidate(os, pathext, &candidate);
    }

    let path_env = path_env?;
    let separator = if os == Os::Windows { ';' } else { ':' };
    for directory in path_env.split(separator).filter(|part| !part.is_empty()) {
        let candidate = Path::new(directory).join(command);
        if let Some(found) = resolve_candidate(os, pathext, &candidate) {
            return Some(found);
        }
    }
    None
}

fn is_absolute(os: Os, command: &str) -> bool {
    if os == Os::Windows {
        let bytes = command.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/');
        drive || command.starts_with("\\\\")
    } else {
        Path::new(command).is_absolute()
    }
}

fn resolve_candidate(os: Os, pathext: Option<&str>, candidate: &Path) -> Option<PathBuf> {
    match os {
        Os::Windows => {
            if let Some(found) = windows_lookup(candidate) {
                return Some(found);
            }
            if candidate.extension().is_none() {
                let name = candidate.file_name()?.to_string_lossy();
                let directory = candidate.parent()?;
                let extensions = pathext.unwrap_or(DEFAULT_PATHEXT);
                for extension in extensions.split(';').filter(|ext| !ext.is_empty()) {
                    let file = format!("{name}{extension}");
                    if let Some(found) = windows_lookup(&directory.join(file)) {
                        return Some(found);
                    }
                }
            }
            None
        }
        _ => is_executable_file(candidate).then(|| candidate.to_path_buf()),
    }
}

fn windows_lookup(path: &Path) -> Option<PathBuf> {
    let directory = path.parent()?;
    let name = path.file_name()?.to_string_lossy();
    let entries = fs::read_dir(directory).ok()?;
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        if entry_name.to_string_lossy().eq_ignore_ascii_case(&name) && entry.path().is_file() {
            return Some(entry.path());
        }
    }
    None
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("loom-exec-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir() -> TempDir {
        TempDir::new()
    }

    #[cfg(unix)]
    fn make_executable(path: &Path, executable: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path).unwrap().permissions();
        let mode = if executable { 0o755 } else { 0o644 };
        permissions.set_mode(mode);
        fs::set_permissions(path, permissions).unwrap();
    }

    #[cfg(not(unix))]
    fn make_executable(_: &Path, _: bool) {}

    #[cfg(unix)]
    #[test]
    fn finds_an_executable_on_a_unix_path() {
        let dir = temp_dir();
        let bin = dir.0.join("loom-test-bin");
        fs::write(&bin, b"#!/bin/sh\n").unwrap();
        make_executable(&bin, true);
        let path = dir.0.to_string_lossy();
        assert_eq!(
            resolve_executable(
                Os::Linux,
                Some(&path),
                None,
                "loom-test-bin",
                Path::new("/")
            ),
            Some(bin)
        );
    }

    #[test]
    fn windows_uses_pathext_and_matches_case_insensitively() {
        let dir = temp_dir();
        let bin = dir.0.join("NPX.CMD");
        fs::write(&bin, b"").unwrap();
        let path = dir.0.to_string_lossy();
        assert_eq!(
            resolve_executable(
                Os::Windows,
                Some(&path),
                Some(".COM;.EXE;.BAT;.CMD"),
                "npx",
                Path::new("C:\\work")
            ),
            Some(bin)
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolves_a_relative_command_with_a_separator_against_the_base() {
        let dir = temp_dir();
        let bin = dir.0.join("bin").join("server");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, b"x").unwrap();
        make_executable(&bin, true);
        assert_eq!(
            resolve_executable(Os::Linux, None, None, "./bin/server", &dir.0),
            Some(bin)
        );
    }

    #[cfg(unix)]
    #[test]
    fn ignores_a_non_executable_file_on_a_unix_path() {
        let dir = temp_dir();
        let bin = dir.0.join("loom-not-executable");
        fs::write(&bin, b"x").unwrap();
        make_executable(&bin, false);
        let path = dir.0.to_string_lossy();
        assert_eq!(
            resolve_executable(
                Os::Linux,
                Some(&path),
                None,
                "loom-not-executable",
                Path::new("/")
            ),
            None
        );
    }

    #[test]
    fn absent_commands_return_none() {
        assert_eq!(
            resolve_executable(
                Os::Linux,
                Some(""),
                None,
                "loom-missing-bin",
                Path::new("/")
            ),
            None
        );
    }
}
