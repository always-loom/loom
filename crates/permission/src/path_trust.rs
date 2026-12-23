//! Persistent permissions for canonical paths approved by the user.

use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct PathTrust(PathBuf);

impl PathTrust {
    pub fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    pub fn contains(&self, path: &Path) -> bool {
        let Some(path) = path.to_str() else {
            return false;
        };
        fs::read_to_string(self.record(path)).is_ok_and(|saved| saved == path)
    }

    pub fn grant(&self, path: &Path) -> io::Result<()> {
        let path = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "path cannot be represented as UTF-8",
            )
        })?;
        nonius_config::update::write_atomic(&self.record(path), path)
    }

    fn record(&self, path: &str) -> PathBuf {
        let key: String = Sha256::digest(path.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.0.join(key)
    }
}
