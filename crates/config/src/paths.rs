//! Resolve global and project configuration paths and environment files.

use crate::env::Environment;
use nonius_platform::{dirs::nonius_home_read, os::Os};
use nonius_protocol::{NoniusError, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConfigPaths {
    pub global_config: Option<PathBuf>,
    pub dotenv: Option<PathBuf>,
    pub project_config: Option<PathBuf>,
}

impl ConfigPaths {
    /// Build file locations from the Nonius data directory and project root.
    pub fn from_roots(global_home: Option<&Path>, project_root: Option<&Path>) -> Self {
        Self {
            global_config: global_home.map(|home| home.join("config.toml")),
            dotenv: project_root.map(|root| root.join(".env")),
            project_config: project_root.map(|root| root.join("nonius.toml")),
        }
    }

    /// Discover configuration locations using the provided environment and project directory.
    pub fn discover(environment: &Environment, project_root: Option<&Path>) -> Result<Self> {
        let home = Os::current().and_then(|os| nonius_home_read(os, environment));
        let current_dir;
        let project_root = match project_root {
            Some(root) => Some(root),
            None => {
                current_dir = std::env::current_dir().map_err(|error| {
                    NoniusError::Config(format!(
                        "could not determine the current project directory: {error}"
                    ))
                })?;
                Some(current_dir.as_path())
            }
        };
        Ok(Self::from_roots(home.as_deref(), project_root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_global_and_project_configuration_paths() {
        let paths = ConfigPaths::from_roots(
            Some(Path::new("/home/test/.nonius")),
            Some(Path::new("/work/project")),
        );

        assert_eq!(
            paths.global_config.as_deref(),
            Some(Path::new("/home/test/.nonius/config.toml"))
        );
        assert_eq!(
            paths.dotenv.as_deref(),
            Some(Path::new("/work/project/.env"))
        );
        assert_eq!(
            paths.project_config.as_deref(),
            Some(Path::new("/work/project/nonius.toml"))
        );
    }

    #[test]
    fn can_resolve_only_project_paths_when_home_is_unavailable() {
        let paths = ConfigPaths::from_roots(None, Some(Path::new("project")));

        assert_eq!(paths.global_config, None);
        assert_eq!(paths.dotenv, Some(PathBuf::from("project/.env")));
        assert_eq!(
            paths.project_config,
            Some(PathBuf::from("project/nonius.toml"))
        );
    }

    #[test]
    fn discovery_uses_nonius_home_override() {
        let environment = Environment::from([("NONIUS_HOME".into(), "custom-home".into())]);
        let paths = ConfigPaths::discover(&environment, Some(Path::new("workspace"))).unwrap();

        assert_eq!(
            paths.global_config,
            Some(PathBuf::from("custom-home/config.toml"))
        );
        assert_eq!(
            paths.project_config,
            Some(PathBuf::from("workspace/nonius.toml"))
        );
    }
}
