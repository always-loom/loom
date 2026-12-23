//! Check configuration and runtime security boundaries.

use nonius_core::{CheckStatus, CoreBuilder};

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
    let workspace = std::env::current_dir().unwrap_or_default();
    for line in crate::doctor_diag::security_diagnostics(builder.data_home(), &workspace) {
        println!("{line}");
    }
    !has_failures
}
