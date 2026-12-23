//! JSON Schema for `config.toml` and `nonius.toml` (editor completion and validation).

use serde_json::{json, Value};

/// Generate a JSON Schema Draft 07 for Nonius configuration files.
pub fn json_schema() -> Value {
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "Nonius Configuration",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "version": { "type": "integer", "minimum": 1, "default": 1 },
            "active_profile": { "type": "string" },
            "default_model": { "type": "string" },
            "providers": {
                "type": "object",
                "additionalProperties": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "base_url": { "type": "string", "format": "uri" },
                        "protocol": { "type": "string", "enum": ["openai", "anthropic"] },
                        "api_key_env": { "type": "string" },
                        "api_key_keyring": { "type": "boolean", "default": false },
                        "prompt_cache": { "type": "boolean", "default": false }
                    }
                }
            },
            "models": {
                "type": "object",
                "additionalProperties": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["provider"],
                    "properties": {
                        "provider": { "type": "string" },
                        "context_window": { "type": "integer", "minimum": 1 },
                        "max_output": { "type": "integer", "minimum": 1 },
                        "input_usd_per_mtok": { "type": "number", "minimum": 0 },
                        "output_usd_per_mtok": { "type": "number", "minimum": 0 },
                        "cache_read_usd_per_mtok": { "type": "number", "minimum": 0 },
                        "cache_write_usd_per_mtok": { "type": "number", "minimum": 0 },
                        "supports_images": { "type": "boolean", "default": false },
                        "supports_pdf": { "type": "boolean", "default": false },
                        "supports_tools": { "type": "boolean", "default": true },
                        "fallback_models": {
                            "type": "array",
                            "items": { "type": "string" },
                            "uniqueItems": true
                        }
                    }
                }
            },
            "profiles": {
                "type": "object",
                "additionalProperties": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "provider": { "type": "string" },
                        "model": { "type": "string" }
                    }
                }
            },
            "tui": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "submit_key": { "type": "string", "enum": ["enter", "ctrl+enter", "alt+enter", "ctrl+shift+enter"] },
                    "paste_burst": { "type": "string", "enum": ["auto", "off"] },
                    "osc52": { "type": "string", "enum": ["auto", "always", "never"] },
                    "copy_on_select": { "type": "boolean" }
                }
            },
            "sandbox": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "policy": { "type": "string", "enum": ["read-only", "workspace-write", "full"] }
                }
            },
            "security": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "audit_log": { "type": "boolean" },
                    "max_session_cost_usd": { "type": "number", "minimum": 0 }
                }
            },
            "mcp": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "servers": {
                        "type": "object",
                        "additionalProperties": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "enabled": { "type": "boolean", "default": true },
                                "command": { "type": "string" },
                                "args": { "type": "array", "items": { "type": "string" } },
                                "cwd": { "type": "string" },
                                "env": { "type": "object", "additionalProperties": { "type": "string" } },
                                "url": { "type": "string", "format": "uri" },
                                "headers": { "type": "object", "additionalProperties": { "type": "string" } },
                                "bearer_token_env": { "type": "string" },
                                "oauth_client_id": { "type": "string" },
                                "oauth_callback_port": { "type": "integer", "minimum": 1, "maximum": 65535 }
                            }
                        }
                    }
                }
            },
            "tools": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "description", "command", "input_schema"],
                    "properties": {
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "command": { "type": "string" },
                        "input_schema": { "type": "string" }
                    }
                }
            },
            "hooks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["event", "command"],
                    "properties": {
                        "event": { "type": "string", "enum": ["session_start", "before_tool", "after_tool", "on_message"] },
                        "match": { "type": "string" },
                        "command": { "type": "string" },
                        "enabled": { "type": "boolean", "default": true },
                        "timeout_ms": { "type": "integer", "minimum": 1 }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_covers_all_top_level_config_sections() {
        let schema = json_schema();
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("schema properties");
        for section in [
            "version",
            "active_profile",
            "default_model",
            "providers",
            "models",
            "profiles",
            "tui",
            "sandbox",
            "security",
            "mcp",
            "tools",
            "hooks",
        ] {
            assert!(properties.contains_key(section), "missing {section}");
        }
    }
}
