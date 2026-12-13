use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(directory)
        .expect("read bundled skills")
        .map(|entry| entry.expect("read bundled skill entry").path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if matches!(
            name,
            ".git" | "node_modules" | "target" | "__pycache__" | ".DS_Store"
        ) {
            continue;
        }
        if path.is_dir() {
            collect_files(root, &path, files);
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            files.push(
                path.strip_prefix(root)
                    .expect("skill path under root")
                    .to_path_buf(),
            );
        }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let root = manifest.join("builtin");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect_files(&root, &root, &mut files);
    files.sort();

    let mut generated = String::from("pub const BUILTIN_SKILL_FILES: &[(&str, &[u8])] = &[\n");
    for relative in files {
        let path = relative.to_string_lossy().replace('\\', "/");
        generated.push_str(&format!(
            "    ({path:?}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/builtin/{path}\")) as &[u8]),\n"
        ));
    }
    generated.push_str("] ;\n");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("build output dir"));
    fs::write(output.join("builtin_skills.rs"), generated).expect("write bundled skill index");
}
