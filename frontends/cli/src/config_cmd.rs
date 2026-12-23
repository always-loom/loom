//! Safely display a summary of the effective configuration.

use nonius_core::{ConfigSummary, CoreBuilder};

pub fn run(builder: &CoreBuilder) {
    let summary = builder.config_summary();
    println!("Nonius configuration v{}", summary.version);
    print_value("Active profile", summary.active_profile.as_deref());
    print_value("Active provider", summary.active_provider.as_deref());
    print_value("Active model", summary.active_model.as_deref());
    print_paths(&summary);
    println!("Sandbox policy: {}", summary.sandbox_policy);
    print_list("Provider", &summary.providers);
    print_list("Model", &summary.models);
    print_list("MCP server", &summary.mcp_servers);
    print_list("Custom tool", &summary.custom_tools);
    println!("Secrets are not displayed; run `nonius auth` to check credential status.");
}

fn print_value(label: &str, value: Option<&str>) {
    println!("{label}: {}", value.unwrap_or("not selected"));
}

fn print_paths(summary: &ConfigSummary) {
    print_value("Global configuration", summary.global_config.as_deref());
    print_value("Project configuration", summary.project_config.as_deref());
    print_value("Project environment", summary.dotenv.as_deref());
}

fn print_list(label: &str, values: &[String]) {
    if values.is_empty() {
        println!("{label}: none");
    } else {
        println!("{label}: {}", values.join(", "));
    }
}
