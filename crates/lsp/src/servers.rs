//! Select a language server executable and language for a document.
use std::{ffi::OsString, path::Path};

pub struct Server {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub language: String,
}

pub fn for_file(path: &Path) -> Option<Server> {
    let (program, args, language): (&str, &[&str], &str) = match path.extension()?.to_str()? {
        "rs" => ("rust-analyzer", &[], "rust"),
        "ts" => ("typescript-language-server", &["--stdio"], "typescript"),
        "tsx" => (
            "typescript-language-server",
            &["--stdio"],
            "typescriptreact",
        ),
        "js" => ("typescript-language-server", &["--stdio"], "javascript"),
        "jsx" => (
            "typescript-language-server",
            &["--stdio"],
            "javascriptreact",
        ),
        "py" => ("pyright-langserver", &["--stdio"], "python"),
        _ => return None,
    };
    Some(Server {
        program: program.into(),
        args: args.iter().map(OsString::from).collect(),
        language: language.into(),
    })
}
