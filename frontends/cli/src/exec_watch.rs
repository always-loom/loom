#![allow(dead_code)]

use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ExecTokenSummary {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ExecJsonReport {
    pub schema_version: u8,
    pub ok: bool,
    pub exit_code: i32,
    pub events: Vec<String>,
    pub modified_files: Vec<String>,
    pub tokens: ExecTokenSummary,
}

impl ExecJsonReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("ExecJsonReport serialization should not fail")
    }
}

pub fn exit_code_for_outcome(ok: bool, timed_out: bool, denied: bool) -> i32 {
    if ok {
        0
    } else if timed_out {
        124
    } else if denied {
        13
    } else {
        1
    }
}

#[derive(Clone, Debug)]
pub struct WatchGuard {
    pub debounce: Duration,
    pub max_iterations: usize,
    iterations: usize,
    last_event: Option<Instant>,
}

impl WatchGuard {
    pub fn new(debounce: Duration, max_iterations: usize) -> Self {
        Self {
            debounce,
            max_iterations,
            iterations: 0,
            last_event: None,
        }
    }

    pub fn should_run(&mut self, now: Instant) -> bool {
        if self.iterations >= self.max_iterations {
            return false;
        }
        if let Some(last) = self.last_event {
            if now.duration_since(last) < self.debounce {
                return false;
            }
        }
        self.last_event = Some(now);
        self.iterations += 1;
        true
    }

    pub fn reset_iterations(&mut self) {
        self.iterations = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_json_report_serializes_stable_schema() {
        let report = ExecJsonReport {
            schema_version: 1,
            ok: true,
            exit_code: 0,
            events: vec!["started".to_string(), "completed".to_string()],
            modified_files: vec!["src/lib.rs".to_string()],
            tokens: ExecTokenSummary {
                input_tokens: 120,
                output_tokens: 45,
                cache_read_tokens: 30,
            },
        };

        let json = report.to_json();
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");

        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["ok"], true);
        assert_eq!(value["exit_code"], 0);
        assert_eq!(value["events"], serde_json::json!(["started", "completed"]));
        assert_eq!(value["modified_files"], serde_json::json!(["src/lib.rs"]));
        assert_eq!(value["tokens"]["input_tokens"], 120);
        assert_eq!(value["tokens"]["output_tokens"], 45);
        assert_eq!(value["tokens"]["cache_read_tokens"], 30);
    }

    #[test]
    fn exit_codes_are_deterministic() {
        assert_eq!(exit_code_for_outcome(true, false, false), 0);
        assert_eq!(exit_code_for_outcome(true, true, true), 0);
        assert_eq!(exit_code_for_outcome(false, true, false), 124);
        assert_eq!(exit_code_for_outcome(false, true, true), 124);
        assert_eq!(exit_code_for_outcome(false, false, true), 13);
        assert_eq!(exit_code_for_outcome(false, false, false), 1);
    }

    #[test]
    fn watch_guard_debounces_and_caps_iterations() {
        let mut guard = WatchGuard::new(Duration::from_millis(200), 2);
        let t0 = Instant::now();

        assert!(guard.should_run(t0));
        assert!(!guard.should_run(t0 + Duration::from_millis(100)));
        assert!(guard.should_run(t0 + Duration::from_millis(250)));
        assert!(!guard.should_run(t0 + Duration::from_millis(500)));

        guard.reset_iterations();
        assert!(guard.should_run(t0 + Duration::from_millis(500)));
    }
}
