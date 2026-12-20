#![allow(dead_code)]

use std::future::Future;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspReconnectPolicy {
    pub max_attempts: u32,
    pub attempts: u32,
}

impl LspReconnectPolicy {
    pub fn new(max_attempts: u32) -> Self {
        Self {
            max_attempts,
            attempts: 0,
        }
    }

    pub fn should_reconnect(&mut self) -> bool {
        if self.attempts < self.max_attempts {
            self.attempts += 1;
            true
        } else {
            false
        }
    }

    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspDiagnostic {
    pub path: String,
    pub line: usize,
    pub message: String,
    pub is_error: bool,
}

pub fn filter_diagnostics_for_touched(
    diags: &[LspDiagnostic],
    touched_files: &[&str],
) -> Vec<LspDiagnostic> {
    diags
        .iter()
        .filter(|diag| touched_files.contains(&diag.path.as_str()))
        .cloned()
        .collect()
}

pub async fn with_lsp_timeout<F, T>(duration: Duration, fut: F) -> Result<T, String>
where
    F: Future<Output = T>,
{
    tokio::time::timeout(duration, fut)
        .await
        .map_err(|_| format!("LSP request timed out after {}ms", duration.as_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_policy_caps_and_resets() {
        let mut policy = LspReconnectPolicy::new(2);
        assert!(policy.should_reconnect());
        assert_eq!(policy.attempts, 1);
        assert!(policy.should_reconnect());
        assert_eq!(policy.attempts, 2);
        assert!(!policy.should_reconnect());
        assert_eq!(policy.attempts, 2);

        policy.reset();
        assert_eq!(policy.attempts, 0);
        assert!(policy.should_reconnect());
        assert_eq!(policy.attempts, 1);
    }

    #[test]
    fn filters_diagnostics_to_touched_files_only() {
        let diags = vec![
            LspDiagnostic {
                path: "src/main.rs".to_string(),
                line: 10,
                message: "unused variable".to_string(),
                is_error: false,
            },
            LspDiagnostic {
                path: "src/other.rs".to_string(),
                line: 3,
                message: "type mismatch".to_string(),
                is_error: true,
            },
            LspDiagnostic {
                path: "src/lib.rs".to_string(),
                line: 25,
                message: "missing semicolon".to_string(),
                is_error: true,
            },
        ];

        let filtered = filter_diagnostics_for_touched(&diags, &["src/main.rs", "src/lib.rs"]);
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].path, "src/main.rs");
        assert_eq!(filtered[1].path, "src/lib.rs");
    }

    #[tokio::test]
    async fn timeout_returns_clean_error_on_expiry() {
        let err = with_lsp_timeout(Duration::from_millis(10), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            42
        })
        .await
        .unwrap_err();

        assert!(err.contains("timed out"), "unexpected error: {err}");
    }
}
