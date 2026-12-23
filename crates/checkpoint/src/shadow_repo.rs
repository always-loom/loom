//! Shadow Git repository setup and the small Git command wrapper used by the
//! checkpoint store.

use nonius_protocol::{NoniusError, Result};
use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Output, Stdio};

/// A bare repository plus the workspace it snapshots.
pub struct ShadowRepo {
    root: PathBuf,
    git_dir: PathBuf,
    worktree: PathBuf,
    data_home: PathBuf,
}

impl ShadowRepo {
    /// Open (creating when necessary) the checkpoint repository for `workspace`.
    pub fn open(workspace: &Path, data_home: &Path) -> Result<Self> {
        let workspace = fs::canonicalize(workspace).map_err(|error| {
            NoniusError::Internal(format!(
                "checkpoint: workspace {} could not be opened: {error}",
                workspace.display()
            ))
        })?;
        if !workspace.is_dir() {
            return Err(NoniusError::Internal(
                "checkpoint: workspace must be a directory".into(),
            ));
        }
        fs::create_dir_all(data_home).map_err(|error| {
            NoniusError::Internal(format!(
                "checkpoint: could not create data directory {}: {error}",
                data_home.display()
            ))
        })?;
        let data_home = fs::canonicalize(data_home).map_err(|error| {
            NoniusError::Internal(format!(
                "checkpoint: could not resolve data directory {}: {error}",
                data_home.display()
            ))
        })?;
        let root = data_home.join("checkpoints").join(workspace_id(&workspace));
        let git_dir = root.join("repo");
        let repo = Self {
            root: root.clone(),
            git_dir: git_dir.clone(),
            worktree: workspace.clone(),
            data_home,
        };
        repo.init()?;
        Ok(repo)
    }

    fn init(&self) -> Result<()> {
        if !self.git_dir.join("HEAD").exists() {
            init_bare(&self.git_dir)?;
        }
        let output = self
            .base_command(false)
            .args(["symbolic-ref", "HEAD", "refs/heads/main"])
            .output()
            .map_err(|error| {
                NoniusError::Internal(format!("checkpoint: failed to run git: {error}"))
            })?;
        if !output.status.success() {
            return Err(NoniusError::Internal(format!(
                "checkpoint: could not point HEAD at main: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub fn data_home(&self) -> &Path {
        &self.data_home
    }

    /// Reset the worktree, preserving both the checkpoint data directory (when
    /// `NONIUS_HOME` is inside the workspace) and any file excluded by
    /// [`crate::snapshot::is_secret_filename`].
    pub(crate) fn clean_worktree(&self) -> Result<()> {
        if self.data_home == self.worktree {
            return Err(NoniusError::Internal(
                "checkpoint: data home must not be the workspace root".into(),
            ));
        }
        let data_home_prefix = self
            .data_home
            .strip_prefix(&self.worktree)
            .ok()
            .and_then(|rel| rel.components().next())
            .map(|c| c.as_os_str().to_os_string());
        let output = self.output(
            true,
            &[
                "ls-files",
                "--others",
                "--exclude-per-directory=.gitignore",
                "-z",
            ],
        )?;
        let mut dirs_to_prune = Vec::new();
        for raw in output.split('\0') {
            if raw.is_empty() {
                continue;
            }
            let rel = Path::new(raw);
            if let Some(prefix) = &data_home_prefix {
                if rel.components().next().map(|c| c.as_os_str()) == Some(prefix.as_os_str()) {
                    continue;
                }
            }
            if rel
                .file_name()
                .is_some_and(crate::snapshot::is_secret_filename)
            {
                continue;
            }
            let full = self.worktree.join(rel);
            match fs::symlink_metadata(&full) {
                Ok(meta) if meta.is_dir() => {
                    dirs_to_prune.push(full);
                }
                Ok(_) => {
                    fs::remove_file(&full).map_err(|error| {
                        NoniusError::Internal(format!(
                            "checkpoint: could not remove untracked file {raw}: {error}"
                        ))
                    })?;
                    if let Some(parent) = full.parent() {
                        dirs_to_prune.push(parent.to_path_buf());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(NoniusError::Internal(format!(
                        "checkpoint: could not inspect untracked file {raw}: {error}"
                    )));
                }
            }
        }
        // Prune empty directories bottom-up, never removing the worktree root.
        dirs_to_prune.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        dirs_to_prune.dedup();
        for dir in dirs_to_prune {
            let mut cur = dir.as_path();
            while cur != self.worktree && cur.starts_with(&self.worktree) {
                if fs::remove_dir(cur).is_err() {
                    break;
                }
                match cur.parent() {
                    Some(parent) => cur = parent,
                    None => break,
                }
            }
        }
        Ok(())
    }

    fn base_command(&self, worktree: bool) -> Command {
        let mut command = Command::new("git");
        command
            .arg("--git-dir")
            .arg(git_path(&self.git_dir).as_ref());
        if worktree {
            let path = git_path(&self.worktree);
            command.arg("--work-tree").arg(path.as_ref());
            command.current_dir(path.as_ref());
        }
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Nonius")
            .env("GIT_AUTHOR_EMAIL", "nonius@localhost")
            .env("GIT_COMMITTER_NAME", "Nonius")
            .env("GIT_COMMITTER_EMAIL", "nonius@localhost");
        command
    }

    pub(crate) fn try_run(&self, worktree: bool, args: &[&str]) -> Result<Output> {
        let output = self
            .base_command(worktree)
            .args(args)
            .output()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    NoniusError::Internal(
                        "checkpoint: git executable not found; install git to use checkpoints"
                            .into(),
                    )
                } else {
                    NoniusError::Internal(format!("checkpoint: failed to run git: {error}"))
                }
            })?;
        Ok(output)
    }

    pub(crate) fn run(&self, worktree: bool, args: &[&str]) -> Result<Output> {
        let output = self.try_run(worktree, args)?;
        if output.status.success() {
            Ok(output)
        } else {
            Err(Self::failure(args, &output))
        }
    }

    pub(crate) fn run_with_input(
        &self,
        worktree: bool,
        args: &[&str],
        input: &[u8],
    ) -> Result<Output> {
        let mut command = self.base_command(worktree);
        command
            .current_dir(git_path(&self.worktree))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            NoniusError::Internal(format!("checkpoint: failed to run git: {error}"))
        })?;
        {
            let mut stdin = child.stdin.take().ok_or_else(|| {
                NoniusError::Internal("checkpoint: git stdin was not available".into())
            })?;
            stdin.write_all(input).map_err(|error| {
                NoniusError::Internal(format!("checkpoint: failed to write git input: {error}"))
            })?;
        }
        let output = child.wait_with_output().map_err(|error| {
            NoniusError::Internal(format!("checkpoint: failed to wait for git: {error}"))
        })?;
        if output.status.success() {
            Ok(output)
        } else {
            Err(Self::failure(args, &output))
        }
    }

    pub(crate) fn output(&self, worktree: bool, args: &[&str]) -> Result<String> {
        let output = self.run(worktree, args)?;
        String::from_utf8(output.stdout).map_err(|error| {
            NoniusError::Internal(format!(
                "checkpoint: git returned non-UTF-8 output: {error}"
            ))
        })
    }

    pub(crate) fn head_commit(&self) -> Result<Option<String>> {
        let output = self.try_run(false, &["rev-parse", "--verify", "refs/heads/main"])?;
        if output.status.success() {
            Ok(Some(
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            ))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn ref_hash(&self, reference: &str) -> Result<Option<String>> {
        let output = self.try_run(false, &["rev-parse", "--verify", reference])?;
        if output.status.success() {
            Ok(Some(
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            ))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool> {
        let output = self.try_run(
            false,
            &["merge-base", "--is-ancestor", ancestor, descendant],
        )?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(Self::failure(&["merge-base", "--is-ancestor"], &output)),
        }
    }

    pub(crate) fn commit_tree(
        &self,
        tree: &str,
        parent: Option<&str>,
        message: &str,
    ) -> Result<String> {
        let mut command = self.base_command(false);
        command.arg("commit-tree").arg(tree);
        if let Some(parent) = parent {
            command.arg("-p").arg(parent);
        }
        command.arg("-m").arg(message);
        let output = command.output().map_err(|error| {
            NoniusError::Internal(format!("checkpoint: failed to run git: {error}"))
        })?;
        if !output.status.success() {
            return Err(Self::failure(&["commit-tree"], &output));
        }
        Ok(String::from_utf8(output.stdout)
            .map_err(|error| {
                NoniusError::Internal(format!("checkpoint: non-UTF-8 commit id: {error}"))
            })?
            .trim()
            .to_owned())
    }

    fn failure(args: &[&str], output: &Output) -> NoniusError {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        NoniusError::Internal(format!(
            "checkpoint: git {} failed: {detail}",
            args.join(" ")
        ))
    }

    /// Take the repository-wide exclusive lock used by mutations.
    pub fn lock(&self) -> Result<RepoLock> {
        let path = self.git_dir.join("nonius.lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| {
                NoniusError::Internal(format!(
                    "checkpoint: could not open lock file {}: {error}",
                    path.display()
                ))
            })?;
        file.lock().map_err(|error| {
            NoniusError::Internal(format!(
                "checkpoint: could not lock {}: {error}",
                path.display()
            ))
        })?;
        Ok(RepoLock { file })
    }
}

impl Drop for RepoLock {
    fn drop(&mut self) {
        let _ = fs4::FileExt::unlock(&self.file);
    }
}

pub struct RepoLock {
    file: File,
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Stable directory name for a workspace, independent of the machine's path
/// separator and without leaking the full path into a document name.
pub fn workspace_id(workspace: &Path) -> String {
    let path = workspace.to_string_lossy();
    let first = fnv1a(path.as_bytes());
    let second = fnv1a(format!("{path}\0").as_bytes());
    format!("{first:016x}{second:016x}")
}

// Git for Windows expects ordinary DOS or UNC paths in command arguments.
// Keep the canonical paths inside Nonius so checkpoint directory IDs stay stable.
fn git_path(path: &Path) -> Cow<'_, Path> {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Cow::Borrowed(path);
    };
    let mut normal = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => OsString::from(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            let mut normal = OsString::from(r"\\");
            normal.push(server);
            normal.push("\\");
            normal.push(share);
            normal
        }
        _ => return Cow::Borrowed(path),
    };
    normal.push(components.as_path().as_os_str());
    Cow::Owned(PathBuf::from(normal))
}

fn init_bare(git_dir: &Path) -> Result<()> {
    let argument = git_path(git_dir);
    let output = Command::new("git")
        .args(["init", "--bare", "--initial-branch", "main"])
        .arg(argument.as_ref())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .map_err(|error| {
            NoniusError::Internal(format!("checkpoint: failed to run git: {error}"))
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.contains("unrecognized option") {
        return Err(NoniusError::Internal(format!(
            "checkpoint: could not initialize {}: {}",
            git_dir.display(),
            stderr.trim()
        )));
    }
    // Older Git versions do not know --initial-branch; init and fix HEAD below.
    let output = Command::new("git")
        .args(["init", "--bare"])
        .arg(argument.as_ref())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .map_err(|error| {
            NoniusError::Internal(format!("checkpoint: failed to run git: {error}"))
        })?;
    if !output.status.success() {
        return Err(NoniusError::Internal(format!(
            "checkpoint: could not initialize {}: {}",
            git_dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn git_accepts_ordinary_drive_and_unc_paths() {
        for (input, expected) in [
            (r"\\?\C:\with spaces\repo", r"C:\with spaces\repo"),
            (r"\\?\UNC\server\share\repo", r"\\server\share\repo"),
            (r"C:\work\repo", r"C:\work\repo"),
        ] {
            assert_eq!(git_path(Path::new(input)).as_ref(), Path::new(expected));
        }
    }
}
