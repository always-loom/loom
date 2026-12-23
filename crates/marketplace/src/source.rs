//! Parsing and describing plugin sources.

use std::path::PathBuf;

use nonius_protocol::{NoniusError, Result};

/// How a plugin source is fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// A git repository, optionally pinned to a ref or commit.
    Git,
    /// An npm package published for `npx`/`npm pack`.
    Npx,
    /// A local directory that is copied into the plugin directory.
    Path,
}

/// A plugin source accepted by the installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub kind: SourceKind,
    /// Repository URL, npm package, or local directory path.
    pub value: String,
    /// Optional ref, tag, commit, or npm version.
    pub rev: Option<String>,
}

impl Source {
    /// Parse a source string.
    ///
    /// Accepted forms include `git+https://...`, `https://...`, `git@host:...`,
    /// `npx:package[@version]`, `path:/some/dir`, and a local path. A `owner/repo`
    /// shorthand is expanded to `https://github.com/owner/repo.git`.
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(NoniusError::Config("plugin source is empty".into()));
        }

        let (body, rev) = split_revision(trimmed);

        if let Some(value) = body.strip_prefix("git+") {
            return Ok(Self::git(value.trim(), rev));
        }
        if let Some(value) = body.strip_prefix("npx:") {
            return Ok(Self::npx(value.trim(), rev));
        }
        if let Some(value) = body.strip_prefix("path:") {
            return Ok(Self::path(value.trim(), rev));
        }
        if PathBuf::from(body.as_str()).exists() {
            return Ok(Self::path(body.as_str(), rev));
        }
        if body.contains("://") || body.starts_with("git@") || body.starts_with("ssh://") {
            return Ok(Self::git(&body, rev));
        }
        if body.contains('/') {
            return Ok(Self::git(&format!("https://github.com/{body}.git"), rev));
        }
        Ok(Self::npx(&body, rev))
    }

    fn git(value: &str, rev: Option<String>) -> Self {
        Self {
            kind: SourceKind::Git,
            value: value.to_string(),
            rev,
        }
    }

    fn npx(value: &str, rev: Option<String>) -> Self {
        Self {
            kind: SourceKind::Npx,
            value: value.to_string(),
            rev,
        }
    }

    fn path(value: &str, rev: Option<String>) -> Self {
        Self {
            kind: SourceKind::Path,
            value: value.to_string(),
            rev,
        }
    }

    /// Whether the source must be downloaded instead of copied.
    pub fn is_remote(&self) -> bool {
        !matches!(self.kind, SourceKind::Path)
    }

    /// Whether installing this source changes the machine and should ask first.
    pub fn requires_approval(&self) -> bool {
        self.is_remote()
    }
}

fn split_revision(input: &str) -> (String, Option<String>) {
    if let Some((body, rev)) = input.split_once('#') {
        return (body.to_string(), Some(rev.to_string()));
    }
    if let Some((body, query)) = input.split_once('?') {
        if let Some((_, rev)) = query.split_once("ref=") {
            return (body.to_string(), Some(rev.to_string()));
        }
    }
    if let Some(rest) = input.strip_prefix("npx:") {
        let (package, version) = match rest.rfind('@') {
            Some(index) if index > 0 => (&rest[..index], Some(rest[index + 1..].to_string())),
            _ => (rest, None),
        };
        return (format!("npx:{package}"), version);
    }
    (input.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_git_urls_and_revisions() {
        assert_eq!(
            Source::parse("git+https://example.com/a/b.git#v1.2.3").unwrap(),
            Source {
                kind: SourceKind::Git,
                value: "https://example.com/a/b.git".into(),
                rev: Some("v1.2.3".into()),
            }
        );
        assert_eq!(
            Source::parse("https://example.com/a/b.git").unwrap().kind,
            SourceKind::Git
        );
    }

    #[test]
    fn parses_npx_versions_and_scoped_packages() {
        assert_eq!(
            Source::parse("npx:@scope/pkg@1.2.3").unwrap(),
            Source {
                kind: SourceKind::Npx,
                value: "@scope/pkg".into(),
                rev: Some("1.2.3".into()),
            }
        );
        assert_eq!(Source::parse("npx:pkg").unwrap().rev, None);
    }

    #[test]
    fn parses_paths_and_shorthands() {
        assert_eq!(
            Source::parse("path:/tmp/plugin").unwrap().kind,
            SourceKind::Path
        );
        assert_eq!(
            Source::parse("owner/repo").unwrap().value,
            "https://github.com/owner/repo.git"
        );
    }

    #[test]
    fn rejects_empty_sources() {
        assert!(Source::parse("   ").is_err());
    }
}
