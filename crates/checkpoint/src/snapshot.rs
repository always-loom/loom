//! Snapshotting the workspace into the shadow Git repository.

use crate::shadow_repo::ShadowRepo;
use nonius_protocol::{NoniusError, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One immutable checkpoint: the full tree of a workspace at a point in time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub id: String,
    pub short_id: String,
    pub message: String,
    pub created_at: i64,
    pub parent: Option<String>,
}

impl Checkpoint {
    fn new(id: String, message: String, parent: Option<String>) -> Self {
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        Self {
            short_id: id.chars().take(12).collect(),
            id,
            message,
            created_at,
            parent,
        }
    }

    fn from_parts(id: String, message: String, created_at: i64, parent: Option<String>) -> Self {
        Self {
            short_id: id.chars().take(12).collect(),
            id,
            message,
            created_at,
            parent,
        }
    }

    /// Short id followed by the message, for CLI and TUI output.
    pub fn label(&self) -> String {
        format!("{} {}", self.short_id, self.message)
    }
}

struct FileEntry {
    relative: PathBuf,
    mode: u32,
    is_symlink: bool,
    target: Option<PathBuf>,
}

/// Manages the shadow Git repository for one workspace.
pub struct CheckpointStore {
    pub(crate) repo: ShadowRepo,
}

impl CheckpointStore {
    /// Create the store, initializing the shadow repository on first use.
    pub fn open(workspace: &Path, data_home: &Path) -> Result<Self> {
        Ok(Self {
            repo: ShadowRepo::open(workspace, data_home)?,
        })
    }

    /// Snapshot the workspace. Returns `Ok(None)` when nothing changed since the
    /// newest commit, so automatic snapshots do not create empty commits.
    pub fn snapshot(&self, message: &str) -> Result<Option<Checkpoint>> {
        let _lock = self.repo.lock()?;
        self.snapshot_locked(message)
    }

    fn snapshot_locked(&self, message: &str) -> Result<Option<Checkpoint>> {
        let head = self.repo.head_commit()?;
        if let Some(head) = head.as_deref() {
            self.repo.run(false, &["read-tree", head])?;
        } else {
            self.repo.run(false, &["read-tree", "--empty"])?;
        }

        let entries = self.enumerate()?;
        let hashes = self.hash_entries(&entries)?;
        self.update_index(&entries, &hashes)?;

        let tree = self.repo.output(false, &["write-tree"])?.trim().to_owned();
        if let Some(head) = head.as_deref() {
            let head_tree_arg = format!("{head}^{{tree}}");
            let head_tree = self
                .repo
                .output(false, &["rev-parse", head_tree_arg.as_str()])?
                .trim()
                .to_owned();
            if tree == head_tree {
                return Ok(None);
            }
        }

        let message = if message.trim().is_empty() {
            "checkpoint".to_owned()
        } else {
            message.trim().to_owned()
        };
        let parent = head.as_deref();
        let parent_value = parent.map(str::to_owned);
        let commit = self.repo.commit_tree(&tree, parent, &message)?;
        match self.repo.ref_hash("refs/heads/all")? {
            Some(all) => {
                if self.repo.is_ancestor(&all, &commit)? {
                    self.repo
                        .run(false, &["update-ref", "refs/heads/all", &commit])?;
                }
            }
            None => {
                self.repo
                    .run(false, &["update-ref", "refs/heads/all", &commit])?;
            }
        }
        self.repo
            .run(false, &["update-ref", "refs/heads/main", &commit])?;
        Ok(Some(Checkpoint::new(commit, message, parent_value)))
    }

    fn enumerate(&self) -> Result<Vec<FileEntry>> {
        let walker = ignore::WalkBuilder::new(self.repo.worktree())
            .hidden(false)
            .git_ignore(true)
            .git_global(false)
            .git_exclude(false)
            .parents(false)
            .require_git(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build();
        let mut entries = Vec::new();
        for result in walker {
            let entry = result.map_err(|error| {
                NoniusError::Internal(format!("checkpoint: could not read workspace: {error}"))
            })?;
            let path = entry.path();
            if path == self.repo.git_dir() || path.starts_with(self.repo.git_dir()) {
                continue;
            }
            if path == self.repo.data_home() || path.starts_with(self.repo.data_home()) {
                continue;
            }
            let file_type = entry.file_type().ok_or_else(|| {
                NoniusError::Internal(format!("checkpoint: could not inspect {}", path.display()))
            })?;
            if file_type.is_dir() {
                continue;
            }
            if is_secret_filename(entry.file_name()) {
                continue;
            }
            if file_type.is_symlink() {
                let target = fs::read_link(path).map_err(|error| {
                    NoniusError::Internal(format!(
                        "checkpoint: could not read symlink {}: {error}",
                        path.display()
                    ))
                })?;
                entries.push(FileEntry {
                    relative: self.relative(path)?,
                    mode: 0o120000,
                    is_symlink: true,
                    target: Some(target),
                });
            } else if file_type.is_file() {
                let metadata = fs::metadata(path).map_err(|error| {
                    NoniusError::Internal(format!(
                        "checkpoint: could not read {}: {error}",
                        path.display()
                    ))
                })?;
                let executable = is_executable(&metadata);
                entries.push(FileEntry {
                    relative: self.relative(path)?,
                    mode: if executable { 0o100755 } else { 0o100644 },
                    is_symlink: false,
                    target: None,
                });
            }
            // Sockets, FIFOs, and device files cannot be represented by Git and
            // are intentionally skipped rather than failing a snapshot.
        }
        entries.sort_by(|left, right| left.relative.cmp(&right.relative));
        Ok(entries)
    }

    fn relative(&self, path: &Path) -> Result<PathBuf> {
        let relative = path
            .strip_prefix(self.repo.worktree())
            .map_err(|_| NoniusError::Internal("checkpoint: path escaped the workspace".into()))?;
        relative.to_str().map(PathBuf::from).ok_or_else(|| {
            NoniusError::Internal(format!(
                "checkpoint: workspace path is not valid UTF-8: {}",
                path.display()
            ))
        })
    }

    fn hash_entries(&self, entries: &[FileEntry]) -> Result<Vec<String>> {
        let mut hashes = vec![String::new(); entries.len()];
        let mut batch: Vec<(usize, String)> = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            if entry.is_symlink {
                let target = entry.target.as_ref().ok_or_else(|| {
                    NoniusError::Internal("checkpoint: missing symlink target".into())
                })?;
                hashes[index] = self.hash_bytes(target.to_string_lossy().as_bytes())?;
            } else if let Some(path) = entry.relative.to_str() {
                if path.contains('\n') || path.contains('\r') {
                    let bytes =
                        fs::read(self.repo.worktree().join(&entry.relative)).map_err(|error| {
                            NoniusError::Internal(format!(
                                "checkpoint: could not read {}: {error}",
                                entry.relative.display()
                            ))
                        })?;
                    hashes[index] = self.hash_bytes(&bytes)?;
                } else {
                    batch.push((index, path.to_owned()));
                }
            } else {
                return Err(NoniusError::Internal(format!(
                    "checkpoint: workspace path is not valid UTF-8: {}",
                    entry.relative.display()
                )));
            }
        }

        if !batch.is_empty() {
            let input = batch
                .iter()
                .map(|(_, path)| path.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let output = self.repo.run_with_input(
                false,
                &["hash-object", "-w", "--stdin-paths", "--no-filters"],
                input.as_bytes(),
            )?;
            let stdout = String::from_utf8(output.stdout).map_err(|error| {
                NoniusError::Internal(format!(
                    "checkpoint: git returned non-UTF-8 output: {error}"
                ))
            })?;
            let returned = stdout.lines().collect::<Vec<_>>();
            if returned.len() != batch.len() {
                return Err(NoniusError::Internal(format!(
                    "checkpoint: git hashed {} of {} files",
                    returned.len(),
                    batch.len()
                )));
            }
            for ((index, _), hash) in batch.into_iter().zip(returned) {
                hashes[index] = hash.to_owned();
            }
        }
        Ok(hashes)
    }

    fn hash_bytes(&self, bytes: &[u8]) -> Result<String> {
        let output = self
            .repo
            .run_with_input(false, &["hash-object", "-w", "--stdin"], bytes)?;
        let stdout = String::from_utf8(output.stdout).map_err(|error| {
            NoniusError::Internal(format!("checkpoint: non-UTF-8 git output: {error}"))
        })?;
        Ok(stdout.trim().to_owned())
    }

    fn update_index(&self, entries: &[FileEntry], hashes: &[String]) -> Result<()> {
        let mut input = Vec::new();
        for (entry, hash) in entries.iter().zip(hashes) {
            let path = entry.relative.to_str().ok_or_else(|| {
                NoniusError::Internal(format!(
                    "checkpoint: workspace path is not valid UTF-8: {}",
                    entry.relative.display()
                ))
            })?;
            // `git update-index --index-info` accepts `<mode> <object>\t<path>`.
            let path = if cfg!(windows) {
                std::borrow::Cow::Owned(path.replace('\\', "/"))
            } else {
                std::borrow::Cow::Borrowed(path)
            };
            input.extend_from_slice(format!("{:o} {}\t{path}\0", entry.mode, hash).as_bytes());
        }
        let output = self.repo.run_with_input(
            false,
            &["update-index", "-z", "--add", "--index-info"],
            &input,
        )?;
        if !output.status.success() {
            return Err(NoniusError::Internal(
                "checkpoint: git could not update the index".into(),
            ));
        }
        Ok(())
    }

    /// Newest checkpoints first. A limit of zero returns every commit.
    pub fn list(&self, limit: usize) -> Result<Vec<Checkpoint>> {
        let mut arguments: Vec<String> = vec![
            "log".into(),
            "--all".into(),
            "--format=%H%x1f%ct%x1f%s%x1f%P".into(),
        ];
        if limit > 0 {
            arguments.push("-n".into());
            arguments.push(limit.to_string());
        }
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let output = match self.repo.try_run(false, &arguments) {
            Ok(output) if output.status.success() => output,
            Ok(_) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let stdout = String::from_utf8(output.stdout).map_err(|error| {
            NoniusError::Internal(format!("checkpoint: non-UTF-8 git output: {error}"))
        })?;
        let mut checkpoints = Vec::new();
        for line in stdout.lines() {
            let mut parts = line.split('\x1f');
            let id = parts
                .next()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    NoniusError::Internal("checkpoint: malformed git log output".into())
                })?;
            let created_at = parts
                .next()
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            let message = parts.next().unwrap_or_default().to_owned();
            let parents = parts.next().unwrap_or_default();
            let parent = parents.split_whitespace().next().map(str::to_owned);
            checkpoints.push(Checkpoint::from_parts(
                id.to_owned(),
                message,
                created_at,
                parent,
            ));
        }
        Ok(checkpoints)
    }

    pub(crate) fn checkpoint_by_id(&self, id: &str) -> Result<Checkpoint> {
        self.list(0)?
            .into_iter()
            .find(|checkpoint| checkpoint.id == id)
            .ok_or_else(|| {
                NoniusError::Internal(format!("checkpoint: commit '{id}' no longer exists"))
            })
    }

    /// Resolve a full id, unique prefix, message fragment, or -based index
    /// (1 = newest) to a commit id.
    pub(crate) fn resolve(&self, target: &str) -> Result<String> {
        let checkpoints = self.list(0)?;
        if checkpoints.is_empty() {
            return Err(NoniusError::Internal(
                "checkpoint: there are no checkpoints yet".into(),
            ));
        }
        if let Ok(index) = target.parse::<usize>() {
            if (1..=checkpoints.len()).contains(&index) {
                return Ok(checkpoints[index - 1].id.clone());
            }
        }

        let lower = target.to_ascii_lowercase();
        let mut matches: Vec<&Checkpoint> = checkpoints
            .iter()
            .filter(|checkpoint| checkpoint.id.to_ascii_lowercase().starts_with(&lower))
            .collect();
        if matches.len() == 1 {
            return Ok(matches[0].id.clone());
        }
        if matches.len() > 1 {
            return Err(NoniusError::Internal(format!(
                "checkpoint id '{target}' is ambiguous; matches: {}",
                matches
                    .iter()
                    .map(|checkpoint| checkpoint.short_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }

        matches = checkpoints
            .iter()
            .filter(|checkpoint| checkpoint.message.to_ascii_lowercase().contains(&lower))
            .collect();
        if matches.len() == 1 {
            return Ok(matches[0].id.clone());
        }
        if matches.len() > 1 {
            return Err(NoniusError::Internal(format!(
                "checkpoint message '{target}' is ambiguous; matches: {}",
                matches
                    .iter()
                    .map(|checkpoint| checkpoint.short_id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }

        Err(NoniusError::Internal(format!(
            "checkpoint '{target}' was not found; run /rewind to list checkpoints"
        )))
    }
}

#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &fs::Metadata) -> bool {
    false
}

pub(crate) fn is_secret_filename(file_name: &std::ffi::OsStr) -> bool {
    let lower = file_name.to_string_lossy().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".env" | "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa" | "credentials.json" | ".netrc"
    ) {
        return true;
    }
    if lower.starts_with(".env.") {
        return !matches!(
            lower.as_str(),
            ".env.example" | ".env.sample" | ".env.template"
        );
    }
    lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "nonius-checkpoint-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn enumerate_excludes_secret_filenames() {
        let workspace = TestDir::new("ws");
        let data_home = TestDir::new("data");
        let excluded = [
            ".env",
            ".env.local",
            ".env.production",
            "server.key",
            "cert.pem",
            "id_rsa",
            "id_ed25519",
            "id_ecdsa",
            "id_dsa",
            "keystore.p12",
            "cert.pfx",
            "credentials.json",
            ".netrc",
        ];
        let included = [".env.example", ".env.sample", ".env.template", "main.rs"];
        for name in excluded.into_iter().chain(included) {
            fs::write(workspace.0.join(name), "content").unwrap();
        }

        let store = CheckpointStore::open(&workspace.0, &data_home.0).unwrap();
        let names: Vec<String> = store
            .enumerate()
            .unwrap()
            .into_iter()
            .map(|entry| entry.relative.to_string_lossy().into_owned())
            .collect();

        for name in excluded {
            assert!(!names.contains(&name.to_owned()), "should exclude {name}");
        }
        for name in included {
            assert!(names.contains(&name.to_owned()), "should include {name}");
        }
    }
}
