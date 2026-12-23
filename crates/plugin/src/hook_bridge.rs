//! Bridge a plugin's hook declarations into the runtime hook configuration.

use nonius_config::HookConfig;

use crate::loader::Plugin;

/// Convert all hooks declared by a plugin into runtime `HookConfig` values.
pub fn bridge(plugin: &Plugin) -> Vec<HookConfig> {
    plugin
        .manifest
        .hooks
        .iter()
        .map(|hook| HookConfig {
            event: hook.event.clone(),
            command: hook.command.clone(),
            matcher: hook.matcher.clone(),
            enabled: hook.enabled,
            timeout_ms: hook.timeout_ms,
        })
        .collect()
}

/// Alias for [`bridge`], kept for call sites that describe the action explicitly.
pub fn to_hook_configs(plugin: &Plugin) -> Vec<HookConfig> {
    bridge(plugin)
}
