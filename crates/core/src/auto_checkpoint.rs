#![cfg_attr(not(test), allow(dead_code))]

const RISKY_SHELL_PATTERNS: &[&str] = &[
    "rm -rf",
    "git reset --hard",
    "git clean",
    "chmod -R",
    "mv ",
    "truncate",
    "dd ",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointTrigger {
    MultiFileEdit(usize),
    RiskyShell(String),
}

pub fn should_auto_checkpoint(
    edited_files: &[&str],
    shell_cmd: Option<&str>,
) -> Option<CheckpointTrigger> {
    if edited_files.len() >= 2 {
        return Some(CheckpointTrigger::MultiFileEdit(edited_files.len()));
    }
    if let Some(cmd) = shell_cmd {
        if RISKY_SHELL_PATTERNS.iter().any(|pat| cmd.contains(pat)) {
            return Some(CheckpointTrigger::RiskyShell(cmd.to_string()));
        }
    }
    None
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AutoCheckpointLog {
    pub entries: Vec<(CheckpointTrigger, String)>,
}

impl AutoCheckpointLog {
    pub fn record_if_needed(
        &mut self,
        edited_files: &[&str],
        shell_cmd: Option<&str>,
        label: &str,
    ) -> bool {
        if let Some(trigger) = should_auto_checkpoint(edited_files, shell_cmd) {
            self.entries.push((trigger, label.to_string()));
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_on_multi_file_edit() {
        let mut log = AutoCheckpointLog::default();
        let files = ["src/a.rs", "src/b.rs"];

        assert_eq!(
            should_auto_checkpoint(&files, None),
            Some(CheckpointTrigger::MultiFileEdit(2))
        );
        assert!(log.record_if_needed(&files, None, "refactor"));
        assert_eq!(log.entries.len(), 1);
        assert_eq!(
            log.entries[0],
            (CheckpointTrigger::MultiFileEdit(2), "refactor".to_string())
        );
    }

    #[test]
    fn ignores_single_safe_edit() {
        let mut log = AutoCheckpointLog::default();
        let files = ["src/a.rs"];

        assert_eq!(should_auto_checkpoint(&files, Some("cargo check")), None);
        assert!(!log.record_if_needed(&files, Some("cargo check"), "check"));
        assert!(log.entries.is_empty());
    }

    #[test]
    fn triggers_on_risky_shell_command() {
        let mut log = AutoCheckpointLog::default();
        let cmd = "git reset --hard HEAD~1";

        assert_eq!(
            should_auto_checkpoint(&[], Some(cmd)),
            Some(CheckpointTrigger::RiskyShell(cmd.to_string()))
        );
        assert!(log.record_if_needed(&[], Some(cmd), "reset"));
        assert_eq!(log.entries.len(), 1);
        assert_eq!(
            log.entries[0],
            (
                CheckpointTrigger::RiskyShell(cmd.to_string()),
                "reset".to_string()
            )
        );
    }
}
