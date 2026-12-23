use std::{env, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=NONIUS_BUILD_COMMIT");
    if let Ok(metadata) = std::fs::read_to_string("../../.git/HEAD") {
        println!("cargo:rerun-if-changed=../../.git/HEAD");
        if let Some(reference) = metadata.trim().strip_prefix("ref: ") {
            let path = Path::new("../../.git").join(reference);
            if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    let commit = env::var("NONIUS_BUILD_COMMIT").ok().or_else(|| {
        let output = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    });
    let commit = commit
        .as_deref()
        .map(str::trim)
        .filter(|value| value.len() >= 7 && value.bytes().all(|byte| byte.is_ascii_hexdigit()));
    println!(
        "cargo:rustc-env=NONIUS_COMMIT={}",
        commit.unwrap_or("unknown")
    );
    if let Ok(target) = env::var("TARGET") {
        println!("cargo:rustc-env=NONIUS_TARGET={target}");
    }
}
