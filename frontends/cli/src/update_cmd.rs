//! Compare the installed version with the latest stable GitHub release.
use loom_protocol::{LoomError, Result};
use reqwest::StatusCode;
use semver::Version;
use serde::Deserialize;
use std::time::Duration;

const RELEASES: &str = "https://github.com/pandhu-rendra/loom/releases";
const LATEST: &str = "https://api.github.com/repos/pandhu-rendra/loom/releases/latest";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

pub async fn run() -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("loom/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| network_error())?
        .get(LATEST)
        .send()
        .await
        .map_err(|_| network_error())?;
    if response.status() == StatusCode::NOT_FOUND {
        println!("Installed version: {current}. No stable release is available at {RELEASES}.");
        return Ok(());
    }
    let release: Release = response
        .error_for_status()
        .map_err(|_| network_error())?
        .json()
        .await
        .map_err(|_| network_error())?;
    let latest = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    let latest_version = Version::parse(latest)
        .map_err(|_| LoomError::Config("the release tag is not a valid semantic version".into()))?;
    let installed = Version::parse(current)
        .map_err(|_| LoomError::Internal("the binary version is invalid".into()))?;
    if latest_version.cmp_precedence(&installed).is_gt() {
        println!("Version {latest} is available. Installed version: {current}.\n{RELEASES}");
    } else {
        println!("Installed version: {current}. Latest stable release: {latest}.");
    }
    Ok(())
}

fn network_error() -> LoomError {
    LoomError::Network("failed to fetch release information from GitHub".into())
}
