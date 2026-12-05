//! Pemilihan shell dan quoting argumen sebagai fungsi murni.

use crate::os::{Os, ShellKind};

/// Shell yang dipilih, termasuk argumen untuk menjalankan command non-interaktif.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellSelection {
    pub kind: ShellKind,
    pub program: String,
    pub command_args: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellQuoteError {
    UnsupportedCmdCharacters,
}

impl std::fmt::Display for ShellQuoteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedCmdCharacters => {
                formatter.write_str("argumen memuat karakter yang tidak aman untuk cmd.exe")
            }
        }
    }
}

impl std::error::Error for ShellQuoteError {}

/// Memilih shell menggunakan daftar executable yang sudah ditemukan oleh pemanggil.
///
/// Jika daftar Windows kosong, `pwsh` dipakai sebagai kandidat utama; pemanggil tetap
/// bertanggung jawab melaporkan kegagalan saat executable tidak tersedia.
pub fn select_shell(os: Os, shell_env: Option<&str>, available: &[&str]) -> Option<ShellSelection> {
    match os {
        Os::Linux | Os::Macos => {
            let program = shell_env
                .filter(|value| !value.trim().is_empty())
                .unwrap_or("/bin/sh");
            Some(ShellSelection {
                kind: ShellKind::Sh,
                program: program.to_owned(),
                command_args: vec!["-c".to_owned()],
            })
        }
        Os::Windows => {
            let preferred = [
                (
                    "pwsh",
                    ShellKind::PowerShell,
                    vec!["-NoProfile", "-NonInteractive", "-Command"],
                ),
                (
                    "powershell.exe",
                    ShellKind::PowerShell,
                    vec!["-NoProfile", "-NonInteractive", "-Command"],
                ),
                ("cmd.exe", ShellKind::Cmd, vec!["/d", "/s", "/c"]),
            ];
            let selected = if available.is_empty() {
                preferred.first()
            } else {
                preferred.iter().find(|(program, _, _)| {
                    available
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(program))
                })
            }?;
            Some(ShellSelection {
                kind: selected.1,
                program: selected.0.to_owned(),
                command_args: selected.2.iter().map(|arg| (*arg).to_owned()).collect(),
            })
        }
    }
}

/// Mengutip satu argumen untuk shell yang dipilih.
///
/// `cmd.exe` menolak karakter yang bisa menjalankan ekspansi meski argumen dikutip.
pub fn quote_argument(kind: ShellKind, argument: &str) -> Result<String, ShellQuoteError> {
    match kind {
        ShellKind::Sh => Ok(format!("'{}'", argument.replace('\'', "'\"'\"'"))),
        ShellKind::PowerShell => Ok(format!("'{}'", argument.replace('\'', "''"))),
        ShellKind::Cmd => quote_cmd_argument(argument),
    }
}

fn quote_cmd_argument(argument: &str) -> Result<String, ShellQuoteError> {
    if argument
        .chars()
        .any(|character| matches!(character, '%' | '!' | '"' | '\n' | '\r'))
    {
        return Err(ShellQuoteError::UnsupportedCmdCharacters);
    }
    let trailing_backslashes = argument
        .chars()
        .rev()
        .take_while(|character| *character == '\\')
        .count();
    Ok(format!(
        "\"{argument}{}\"",
        "\\".repeat(trailing_backslashes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_unix_shell_from_environment_or_fallback() {
        let selected = select_shell(Os::Linux, Some("/usr/bin/zsh"), &[]).unwrap();
        assert_eq!(selected.program, "/usr/bin/zsh");
        assert_eq!(selected.command_args, ["-c"]);

        let fallback = select_shell(Os::Macos, None, &[]).unwrap();
        assert_eq!(fallback.program, "/bin/sh");
    }

    #[test]
    fn selects_windows_shell_in_preference_order_case_insensitively() {
        let selected = select_shell(Os::Windows, None, &["cmd.exe", "POWERSHELL.EXE"]).unwrap();
        assert_eq!(selected.program, "powershell.exe");
        assert_eq!(
            selected.command_args,
            ["-NoProfile", "-NonInteractive", "-Command"]
        );

        let fallback = select_shell(Os::Windows, None, &["cmd.exe"]).unwrap();
        assert_eq!(fallback.kind, ShellKind::Cmd);
    }

    #[test]
    fn fails_when_no_windows_shell_is_available() {
        assert_eq!(select_shell(Os::Windows, None, &["other.exe"]), None);
    }

    #[test]
    fn quotes_arguments_for_each_shell_family() {
        assert_eq!(
            quote_argument(ShellKind::Sh, "it's fine"),
            Ok("'it'\"'\"'s fine'".to_owned())
        );
        assert_eq!(
            quote_argument(ShellKind::PowerShell, "it's fine"),
            Ok("'it''s fine'".to_owned())
        );
        assert_eq!(
            quote_argument(ShellKind::Cmd, "a & b"),
            Ok("\"a & b\"".to_owned())
        );
    }

    #[test]
    fn refuses_cmd_expansion_and_line_break_characters() {
        for argument in ["%PATH%", "!variable!", "a\"b", "first\nsecond"] {
            assert_eq!(
                quote_argument(ShellKind::Cmd, argument),
                Err(ShellQuoteError::UnsupportedCmdCharacters)
            );
        }
    }

    #[test]
    fn preserves_trailing_backslashes_for_windows_argument_parsing() {
        assert_eq!(
            quote_argument(ShellKind::Cmd, r"C:\folder\"),
            Ok("\"C:\\folder\\\\\"".to_owned())
        );
    }
}
