//! Check configuration and runtime security boundaries.

use nonius_core::{CheckStatus, CoreBuilder};
use std::{
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};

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
    if let Some((provider, base_url)) = active_provider_base_url(builder) {
        let (reachable, detail) = check_endpoint_reachable(&base_url);
        let (label, marker) = if reachable {
            ("OK", "[ok]")
        } else {
            ("WARNING", "[warn]")
        };
        println!("{marker} provider reachability ({provider}): {label} — {detail}");
    }
    let workspace = std::env::current_dir().unwrap_or_default();
    for line in crate::doctor_diag::security_diagnostics(builder.data_home(), &workspace) {
        println!("{line}");
    }
    !has_failures
}

fn active_provider_base_url(builder: &CoreBuilder) -> Option<(String, String)> {
    let summary = builder.config_summary();
    let provider = summary.active_provider?;
    let entry = builder.config().providers.get(&provider)?;
    Some((provider, entry.base_url.clone()?))
}

fn check_endpoint_reachable(base_url: &str) -> (bool, String) {
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return (false, format!("invalid base_url: {base_url}"));
    };
    let Some(host) = url.host_str() else {
        return (false, format!("missing host in base_url: {base_url}"));
    };
    let Some(port) = url.port_or_known_default() else {
        return (false, format!("unknown port for base_url: {base_url}"));
    };
    let addr = match (host, port).to_socket_addrs() {
        Ok(mut addrs) => match addrs.next() {
            Some(addr) => addr,
            None => return (false, format!("could not resolve {host}:{port}")),
        },
        Err(error) => return (false, format!("could not resolve {host}:{port}: {error}")),
    };
    match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
        Ok(_) => (true, format!("reachable ({host}:{port})")),
        Err(error) => (false, format!("unreachable ({host}:{port}): {error}")),
    }
}
