//! Check configuration and runtime security boundaries.

use loom_core::{CheckStatus, CoreBuilder};

pub fn run(builder: &CoreBuilder) -> bool {
    let checks = builder.doctor_report();
    let mut has_failures = false;
    for check in checks {
        let (label, marker) = match check.status {
            CheckStatus::Pass => ("OK", "[ok]"),
            CheckStatus::Warning => ("WARNING", "[warn]"),
            CheckStatus::Fail => {
                has_failures = true;
                ("FAILED", "[fail]")
            }
        };
        println!("{marker} {}: {} — {}", check.name, label, check.detail);
    }
    !has_failures
}
