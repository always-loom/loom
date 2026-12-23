//! Private workspace copy for an AppContainer process.

use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Error, ErrorKind, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
enum Entry {
    Directory,
    File([u8; 32]),
}

type Snapshot = BTreeMap<PathBuf, Entry>;

struct SnapshotBackup {
    _directory: tempfile::TempDir,
    files: BTreeMap<PathBuf, PathBuf>,
}

pub(super) struct StagedWorkspace {
    baseline: Snapshot,
}

impl StagedWorkspace {
    pub(super) fn copy(source: &Path, destination: &Path) -> io::Result<Self> {
        fs::create_dir(destination)?;
        let mut baseline = Snapshot::new();
        scan(source, Path::new(""), Some(destination), &mut baseline)?;
        Ok(Self { baseline })
    }

    pub(super) fn apply(&self, stage: &Path, destination: &Path) -> io::Result<()> {
        let workspace_id: String = Sha256::digest(destination.as_os_str().as_encoded_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(std::env::temp_dir().join(format!("nonius-appcontainer-{workspace_id}.lock")))?;
        lock.lock()?;
        for root in [stage, destination] {
            let metadata = fs::symlink_metadata(root)?;
            if !metadata.is_dir() || is_link(&metadata) || root.canonicalize()? != root {
                return Err(conflict(
                    root,
                    "expected an unchanged, regular workspace directory",
                ));
            }
        }
        let mut staged = Snapshot::new();
        scan(stage, Path::new(""), None, &mut staged)?;

        for (path, before) in &self.baseline {
            let after = staged.get(path);
            if after != Some(before) {
                check_current(destination, path, Some(before))?;
                if after.is_none() && matches!(before, Entry::Directory) {
                    for child in fs::read_dir(destination.join(path))? {
                        if !self.baseline.contains_key(&path.join(child?.file_name())) {
                            return Err(conflict(
                                path,
                                "workspace gained entries while the command was running",
                            ));
                        }
                    }
                }
                if let Some(after) = after {
                    if matches!(before, Entry::Directory) || matches!(after, Entry::Directory) {
                        return Err(conflict(
                            path,
                            "cannot replace a file with a directory or vice versa",
                        ));
                    }
                }
            }
        }
        for path in staged
            .keys()
            .filter(|path| !self.baseline.contains_key(*path))
        {
            check_current(destination, path, None)?;
        }

        let backup = backup_changed_files(destination, &self.baseline, &staged)?;

        // Delete children first to preserve directories that still contain data.
        // Windows `std::fs` lacks handle-relative unlink/replace syscalls, so
        // re-check each entry immediately before mutating it to narrow TOCTOU
        // under the advisory workspace lock.
        let result: io::Result<()> = (|| {
            for (path, entry) in self.baseline.iter().rev() {
                if !staged.contains_key(path) {
                    check_current(destination, path, Some(entry))?;
                    let target = destination.join(path);
                    match entry {
                        Entry::Directory => fs::remove_dir(target)?,
                        Entry::File(_) => fs::remove_file(target)?,
                    }
                }
            }
            for (path, entry) in &staged {
                if self.baseline.get(path) == Some(entry) {
                    continue;
                }
                let target = destination.join(path);
                match entry {
                    Entry::Directory => fs::create_dir(target)?,
                    Entry::File(_) => {
                        let parent = target
                            .parent()
                            .ok_or_else(|| conflict(path, "missing parent"))?;
                        let mut output = tempfile::NamedTempFile::new_in(parent)?;
                        io::copy(&mut File::open(stage.join(path))?, &mut output)?;
                        if let Some(expected) = self.baseline.get(path) {
                            check_current(destination, path, Some(expected))?;
                            output.persist(target).map_err(|error| error.error)?;
                        } else {
                            output
                                .persist_noclobber(target)
                                .map_err(|error| error.error)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            return match rollback_changes(destination, &self.baseline, &staged, &backup.files) {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(Error::other(format!(
                    "workspace update failed ({error}); rollback was incomplete ({rollback_error})"
                ))),
            };
        }
        Ok(())
    }
}

fn backup_changed_files(
    destination: &Path,
    baseline: &Snapshot,
    staged: &Snapshot,
) -> io::Result<SnapshotBackup> {
    let parent = destination
        .parent()
        .ok_or_else(|| Error::other("workspace has no parent directory"))?;
    let directory = tempfile::tempdir_in(parent)?;
    let mut files = BTreeMap::new();
    for (index, (path, entry)) in baseline.iter().enumerate() {
        let Entry::File(expected) = entry else {
            continue;
        };
        if staged.get(path) == Some(entry) {
            continue;
        }
        let source_path = destination.join(path);
        let meta = fs::symlink_metadata(&source_path)?;
        if is_link(&meta) || !meta.is_file() {
            return Err(conflict(path, "expected a regular workspace file"));
        }
        let mut source = File::open(&source_path)?;
        let handle_meta = source.metadata()?;
        if is_link(&handle_meta) || !handle_meta.is_file() {
            return Err(conflict(path, "expected a regular workspace file"));
        }
        let backup = directory.path().join(index.to_string());
        let mut dest = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            io::Write::write_all(&mut dest, &buffer[..read])?;
        }
        let actual: [u8; 32] = hasher.finalize().into();
        if &actual != expected {
            return Err(conflict(
                path,
                "workspace changed while backing up files",
            ));
        }
        files.insert(path.clone(), backup);
    }
    Ok(SnapshotBackup {
        _directory: directory,
        files,
    })
}

fn rollback_changes(
    destination: &Path,
    baseline: &Snapshot,
    staged: &Snapshot,
    backups: &BTreeMap<PathBuf, PathBuf>,
) -> io::Result<()> {
    let mut failures = Vec::new();
    for (path, entry) in staged.iter().rev() {
        if baseline.contains_key(path) {
            continue;
        }
        let target = destination.join(path);
        let result = match entry {
            Entry::Directory => fs::remove_dir(&target),
            Entry::File(expected) => match digest(&target) {
                Ok(actual) if &actual == expected => fs::remove_file(&target),
                Ok(_) => Err(conflict(path, "new file changed during rollback")),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            },
        };
        if let Err(error) = result {
            if error.kind() != ErrorKind::NotFound {
                failures.push(format!("{}: {error}", path.display()));
            }
        }
    }

    for (path, entry) in baseline {
        if matches!(entry, Entry::Directory) && staged.get(path) != Some(entry) {
            if let Err(error) = fs::create_dir_all(destination.join(path)) {
                failures.push(format!("{}: {error}", path.display()));
            }
        }
    }

    for (path, backup) in backups {
        let target = destination.join(path);
        let expected = staged.get(path);
        let current = match fs::symlink_metadata(&target) {
            Ok(metadata) if is_link(&metadata) || !metadata.is_file() => {
                failures.push(format!(
                    "{}: changed type during rollback; refusing to overwrite",
                    path.display()
                ));
                continue;
            }
            Ok(_) => match digest(&target) {
                Ok(current) => Some(current),
                Err(error) => {
                    failures.push(format!("{}: {error}", path.display()));
                    continue;
                }
            },
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                failures.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        if let Some(current) = current {
            if matches!(baseline.get(path), Some(Entry::File(original)) if *original == current) {
                continue;
            }
            if !matches!(expected, Some(Entry::File(expected)) if *expected == current) {
                failures.push(format!(
                    "{}: changed concurrently; refusing to overwrite during rollback",
                    path.display()
                ));
                continue;
            }
        }
        let Some(parent) = target.parent() else {
            failures.push(format!("{}: missing parent directory", path.display()));
            continue;
        };
        let result: io::Result<()> = (|| {
            let mut restored = tempfile::NamedTempFile::new_in(parent)?;
            io::copy(&mut File::open(backup)?, &mut restored)?;
            restored.persist(&target).map_err(|error| error.error)?;
            Ok(())
        })();
        if let Err(error) = result {
            failures.push(format!("{}: {error}", path.display()));
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::other(failures.join("; ")))
    }
}

fn scan(
    root: &Path,
    relative: &Path,
    copy_to: Option<&Path>,
    snapshot: &mut Snapshot,
) -> io::Result<()> {
    for child in fs::read_dir(root.join(relative))? {
        let path = relative.join(child?.file_name());
        let source = root.join(&path);
        let metadata = fs::symlink_metadata(&source)?;
        if is_link(&metadata) {
            if copy_to.is_some() {
                continue;
            }
            return Err(conflict(
                &path,
                "reparse points and symlinks cannot be exported",
            ));
        }
        let entry = if metadata.is_dir() {
            if let Some(destination) = copy_to {
                fs::create_dir(destination.join(&path))?;
            }
            scan(root, &path, copy_to, snapshot)?;
            Entry::Directory
        } else if metadata.is_file() {
            if let Some(destination) = copy_to {
                let target = destination.join(&path);
                fs::copy(&source, &target)?;
                Entry::File(digest(&target)?)
            } else {
                Entry::File(digest(&source)?)
            }
        } else {
            return Err(conflict(&path, "expected a regular file or directory"));
        };
        snapshot.insert(path, entry);
    }
    Ok(())
}

fn check_current(root: &Path, relative: &Path, expected: Option<&Entry>) -> io::Result<()> {
    let mut path = root.to_path_buf();
    for component in relative.components() {
        path.push(component);
        let metadata = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound && expected.is_none() => {
                return Ok(())
            }
            result => result?,
        };
        if is_link(&metadata) {
            return Err(conflict(
                relative,
                "workspace path is a reparse point or symlink",
            ));
        }
    }
    let metadata = fs::symlink_metadata(&path)?;
    if is_link(&metadata) {
        return Err(conflict(
            relative,
            "workspace path is a reparse point or symlink",
        ));
    }
    let actual = if metadata.is_dir() {
        Entry::Directory
    } else if metadata.is_file() {
        let mut file = File::open(&path)?;
        let handle_meta = file.metadata()?;
        if is_link(&handle_meta) || !handle_meta.is_file() {
            return Err(conflict(
                relative,
                "workspace path changed to a non-regular entry",
            ));
        }
        Entry::File(digest_file(&mut file)?)
    } else {
        return Err(conflict(
            relative,
            "expected a regular workspace file or directory",
        ));
    };
    if expected != Some(&actual) {
        return Err(conflict(
            relative,
            "workspace changed while the command was running",
        ));
    }
    Ok(())
}

fn digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    digest_file(&mut file)
}

fn digest_file(file: &mut File) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut reader = io::BufReader::new(file);
    let mut buffer = [0; 16 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().into())
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn conflict(path: &Path, message: &str) -> Error {
    Error::other(format!("{}: {message}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn rejects_staged_links_before_copying_changes() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let original = root.join("original");
        let stage = root.join("stage");
        fs::create_dir(&original).unwrap();
        let snapshot = StagedWorkspace::copy(&original, &stage).unwrap();

        fs::write(stage.join("valid.txt"), "change").unwrap();
        std::os::unix::fs::symlink(&original, stage.join("link")).unwrap();
        assert!(snapshot.apply(&stage, &original).is_err());
        assert!(!original.join("valid.txt").exists());
    }

    #[test]
    fn validates_workspace_before_exporting_changed_files() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let original = root.join("original");
        let stage = root.join("stage");
        fs::create_dir(&original).unwrap();
        fs::write(original.join("original.txt"), "before").unwrap();
        let snapshot = StagedWorkspace::copy(&original, &stage).unwrap();

        fs::create_dir(stage.join("new")).unwrap();
        fs::write(stage.join("new/file.txt"), "created").unwrap();
        fs::write(stage.join("original.txt"), "child edit").unwrap();
        fs::write(original.join("original.txt"), "concurrent edit").unwrap();

        assert!(snapshot.apply(&stage, &original).is_err());
        assert!(!original.join("new").exists());
        fs::write(original.join("original.txt"), "before").unwrap();
        snapshot.apply(&stage, &original).unwrap();
        assert_eq!(
            fs::read_to_string(original.join("new/file.txt")).unwrap(),
            "created"
        );
        assert_eq!(
            fs::read_to_string(original.join("original.txt")).unwrap(),
            "child edit"
        );
    }

    #[test]
    fn rollback_restores_deleted_and_replaced_files_after_partial_apply() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let original = root.join("original");
        let stage = root.join("stage");
        fs::create_dir(&original).unwrap();
        fs::write(original.join("replace.txt"), "before").unwrap();
        fs::write(original.join("delete.txt"), "restore me").unwrap();
        let snapshot = StagedWorkspace::copy(&original, &stage).unwrap();

        fs::write(stage.join("replace.txt"), "after").unwrap();
        fs::remove_file(stage.join("delete.txt")).unwrap();
        fs::write(stage.join("new.txt"), "new").unwrap();
        let mut staged = Snapshot::new();
        scan(&stage, Path::new(""), None, &mut staged).unwrap();
        let backup = backup_changed_files(&original, &snapshot.baseline, &staged).unwrap();

        fs::write(original.join("replace.txt"), "after").unwrap();
        fs::remove_file(original.join("delete.txt")).unwrap();
        rollback_changes(&original, &snapshot.baseline, &staged, &backup.files).unwrap();

        assert_eq!(
            fs::read_to_string(original.join("replace.txt")).unwrap(),
            "before"
        );
        assert_eq!(
            fs::read_to_string(original.join("delete.txt")).unwrap(),
            "restore me"
        );
        assert!(!original.join("new.txt").exists());
    }
}
