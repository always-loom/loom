//! Validated definition of a config-backed custom tool.

use nonius_protocol::{NoniusError, Result};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 2_000;
const MAX_COMMAND_CHARS: usize = 8_192;

/// A custom tool after config parsing and validation.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomToolSpec {
    name: String,
    description: String,
    argv: Vec<String>,
    input_schema: Value,
}

impl CustomToolSpec {
    /// Parse and validate a custom tool from config fields.
    pub fn new(name: &str, description: &str, command: &str, input_schema: &str) -> Result<Self> {
        let name = validate_name(name)?;
        let description = validate_description(description)?;
        let argv = parse_command(&name, command)?;
        let input_schema = parse_schema(&name, input_schema)?;
        check_schema_shape(&name, &input_schema, "$input_schema")?;
        validate_placeholders(&name, &argv, &input_schema)?;
        Ok(Self {
            name,
            description,
            argv,
            input_schema,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn input_schema(&self) -> &Value {
        &self.input_schema
    }
}

/// Validate arguments against a custom tool schema.
pub fn validate_input(spec: &CustomToolSpec, arguments: &Value) -> Result<()> {
    validate_value(&spec.name, &spec.input_schema, arguments, "arguments")
}

fn config_error(tool: &str, message: impl std::fmt::Display) -> NoniusError {
    NoniusError::Config(format!("custom tool '{tool}': {message}"))
}

fn tool_error(tool: &str, message: impl Into<String>) -> NoniusError {
    NoniusError::Tool {
        name: tool.into(),
        message: message.into(),
    }
}

fn validate_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(config_error("<tool>", "name must not be empty"));
    }
    let valid = name.chars().count() <= MAX_NAME_CHARS
        && name
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if !valid {
        return Err(config_error(
            name,
            "name must be 1-64 characters of ASCII letters, digits, or underscores, starting with a letter or digit",
        ));
    }
    Ok(name.to_owned())
}

fn validate_description(description: &str) -> Result<String> {
    let description = description.trim();
    if description.is_empty() {
        return Err(config_error("<tool>", "description must not be empty"));
    }
    if description.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(config_error(
            "<tool>",
            "description must not exceed 2000 characters",
        ));
    }
    Ok(description.to_owned())
}

fn parse_command(tool: &str, command: &str) -> Result<Vec<String>> {
    let command = command.trim();
    if command.is_empty() {
        return Err(config_error(tool, "command must not be empty"));
    }
    if command.chars().count() > MAX_COMMAND_CHARS {
        return Err(config_error(
            tool,
            "command must not exceed 8192 characters",
        ));
    }
    let argv =
        shlex::split(command).ok_or_else(|| config_error(tool, "command has unbalanced quotes"))?;
    if argv.is_empty() {
        return Err(config_error(tool, "command must contain a program"));
    }
    if argv.iter().any(|argument| argument.contains('\0')) {
        return Err(config_error(tool, "command must not contain NUL bytes"));
    }
    Ok(argv)
}

fn parse_schema(tool: &str, input: &str) -> Result<Value> {
    let input = input.trim();
    if input.is_empty() {
        return Err(config_error(tool, "input_schema must not be empty"));
    }
    let schema: Value = serde_json::from_str(input)
        .map_err(|error| config_error(tool, format!("input_schema is not valid JSON: {error}")))?;
    let schema = schema
        .as_object()
        .ok_or_else(|| config_error(tool, "input_schema root must be a JSON object"))?;
    let type_value = schema
        .get("type")
        .ok_or_else(|| config_error(tool, "input_schema must declare \"type\": \"object\""))?;
    if !type_allows_object(type_value) {
        return Err(config_error(
            tool,
            "input_schema root must have type \"object\" (or an array containing object)",
        ));
    }
    Ok(Value::Object(schema.clone()))
}

fn type_allows_object(type_value: &Value) -> bool {
    match type_value {
        Value::String(kind) => kind == "object",
        Value::Array(kinds) => kinds.iter().any(|kind| kind.as_str() == Some("object")),
        _ => false,
    }
}

fn check_schema_shape(tool: &str, schema: &Value, path: &str) -> Result<()> {
    let schema = schema
        .as_object()
        .ok_or_else(|| config_error(tool, format!("{path} must be a JSON object schema")))?;

    for (key, value) in schema {
        match key.as_str() {
            "$schema" | "title" | "description" => {
                if !value.is_string() {
                    return Err(config_error(
                        tool,
                        format!("{path}/{key} must be a string"),
                    ));
                }
            }
            "default" | "examples" => {}
            "type" => check_type(tool, value, path)?,
            "enum" => {
                if !value.is_array() {
                    return Err(config_error(
                        tool,
                        format!("{path}/enum must be an array"),
                    ));
                }
            }
            "const" => {}
            "minimum" | "maximum" => {
                if !value.is_number() {
                    return Err(config_error(
                        tool,
                        format!("{path}/{key} must be a number"),
                    ));
                }
            }
            "exclusiveMinimum" | "exclusiveMaximum" => {
                if !value.is_number() {
                    return Err(config_error(
                        tool,
                        format!("{path}/{key} must be a number"),
                    ));
                }
            }
            "multipleOf" => {
                let number = value.as_f64().ok_or_else(|| {
                    config_error(tool, format!("{path}/multipleOf must be a number"))
                })?;
                if !number.is_finite() || number <= 0.0 {
                    return Err(config_error(
                        tool,
                        format!("{path}/multipleOf must be a positive number"),
                    ));
                }
            }
            "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties" | "maxProperties" => {
                if as_non_negative_integer(value).is_none() {
                    return Err(config_error(
                        tool,
                        format!("{path}/{key} must be a non-negative integer"),
                    ));
                }
            }
            "pattern" => {
                let pattern = value.as_str().ok_or_else(|| {
                    config_error(tool, format!("{path}/pattern must be a string"))
                })?;
                regex::Regex::new(pattern).map_err(|error| {
                    config_error(
                        tool,
                        format!("{path}/pattern is not a valid regular expression: {error}"),
                    )
                })?;
            }
            "uniqueItems" => {
                if !value.is_boolean() {
                    return Err(config_error(
                        tool,
                        format!("{path}/uniqueItems must be a boolean"),
                    ));
                }
            }
            "items" => check_items(tool, value, &format!("{path}/items"))?,
            "required" => {
                let required = value.as_array().ok_or_else(|| {
                    config_error(tool, format!("{path}/required must be an array"))
                })?;
                for field in required {
                    let field = field.as_str().ok_or_else(|| {
                        config_error(tool, format!("{path}/required must contain only strings"))
                    })?;
                    if field.is_empty() {
                        return Err(config_error(
                            tool,
                            format!("{path}/required must not contain an empty string"),
                        ));
                    }
                }
            }
            "properties" => {
                let properties = value.as_object().ok_or_else(|| {
                    config_error(tool, format!("{path}/properties must be an object"))
                })?;
                for (name, property) in properties {
                    if name.is_empty() {
                        return Err(config_error(
                            tool,
                            format!("{path}/properties must not contain an empty name"),
                        ));
                    }
                    check_schema_shape(tool, property, &format!("{path}/properties/{name}"))?;
                }
            }
            "additionalProperties" => match value {
                Value::Bool(_) => {}
                Value::Object(property) => {
                    check_schema_shape(
                        tool,
                        &Value::Object(property.clone()),
                        &format!("{path}/additionalProperties"),
                    )?;
                }
                _ => {
                    return Err(config_error(
                        tool,
                        format!("{path}/additionalProperties must be a boolean or schema"),
                    ))
                }
            },
            _ => {
                return Err(config_error(
                    tool,
                    format!(
                        "{path} uses unsupported JSON Schema keyword '{key}'; supported keywords are type, enum, const, numeric/string/array/object bounds, properties, required, additionalProperties, and items"
                    ),
                ))
            }
        }
    }
    Ok(())
}

fn check_type(tool: &str, value: &Value, path: &str) -> Result<()> {
    let kinds = match value {
        Value::String(kind) => return check_kind(tool, kind, path),
        Value::Array(kinds) => kinds,
        _ => {
            return Err(config_error(
                tool,
                format!("{path}/type must be a string or an array of strings"),
            ))
        }
    };
    if kinds.is_empty() {
        return Err(config_error(tool, format!("{path}/type must not be empty")));
    }
    for kind in kinds {
        let kind = kind
            .as_str()
            .ok_or_else(|| config_error(tool, format!("{path}/type must contain only strings")))?;
        check_kind(tool, kind, path)?;
    }
    Ok(())
}

fn check_kind(tool: &str, kind: &str, path: &str) -> Result<()> {
    if !matches!(
        kind,
        "object" | "array" | "string" | "boolean" | "number" | "integer" | "null"
    ) {
        return Err(config_error(
            tool,
            format!("{path}/type has unsupported kind '{kind}'"),
        ));
    }
    Ok(())
}

fn check_items(tool: &str, value: &Value, path: &str) -> Result<()> {
    match value {
        Value::Object(schema) => check_schema_shape(tool, &Value::Object(schema.clone()), path),
        Value::Array(schemas) => {
            if schemas.is_empty() {
                return Err(config_error(
                    tool,
                    format!("{path}/items array must not be empty"),
                ));
            }
            for (index, schema) in schemas.iter().enumerate() {
                check_schema_shape(tool, schema, &format!("{path}/{index}"))?;
            }
            Ok(())
        }
        _ => Err(config_error(
            tool,
            format!("{path}/items must be a schema or an array of schemas"),
        )),
    }
}

fn validate_placeholders(tool: &str, argv: &[String], schema: &Value) -> Result<()> {
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let required: BTreeSet<&str> = required.iter().filter_map(Value::as_str).collect();

    for argument in argv {
        for placeholder in placeholders_in(argument) {
            if !properties.contains_key(&placeholder) {
                return Err(config_error(
                    tool,
                    format!("placeholder '{{{placeholder}}}' is not declared in input_schema.properties"),
                ));
            }
            if !required.contains(placeholder.as_str()) {
                return Err(config_error(
                    tool,
                    format!(
                        "placeholder '{{{placeholder}}}' must be listed in input_schema.required"
                    ),
                ));
            }
            let property = &properties[&placeholder];
            if !property_is_command_safe(property) {
                return Err(config_error(
                    tool,
                    format!(
                        "placeholder '{{{placeholder}}}' must be a string, number, or boolean; object/array values cannot be passed to a command"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn property_is_command_safe(schema: &Value) -> bool {
    let schema = schema.as_object();
    let Some(schema) = schema else {
        return true;
    };
    if let Some(type_value) = schema.get("type") {
        let kinds: Vec<&str> = match type_value {
            Value::String(kind) => vec![kind],
            Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
            _ => return true,
        };
        return kinds
            .iter()
            .all(|kind| matches!(*kind, "string" | "number" | "integer" | "boolean"));
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
        return allowed
            .iter()
            .all(|value| matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_)));
    }
    true
}

fn placeholders_in(argument: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = argument.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'{' {
            let rest = &argument[index + 1..];
            if let Some(end) = rest.find('}') {
                let name = &rest[..end];
                if is_placeholder_name(name) {
                    found.push(name.to_owned());
                    index += end + 2;
                    continue;
                }
            }
        }
        index += 1;
    }
    found
}

fn is_placeholder_name(name: &str) -> bool {
    let mut characters = name.chars();
    matches!(characters.next(), Some(first) if first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn as_non_negative_integer(value: &Value) -> Option<u64> {
    let number = value.as_f64()?;
    if number.is_finite() && number >= 0.0 && number <= u64::MAX as f64 && number.fract() == 0.0 {
        Some(number as u64)
    } else {
        None
    }
}

fn validate_value(tool: &str, schema: &Value, value: &Value, path: &str) -> Result<()> {
    let schema = schema
        .as_object()
        .ok_or_else(|| tool_error(tool, format!("input schema at {path} must be an object")))?;

    if let Some(type_value) = schema.get("type") {
        let kinds: Vec<&str> = match type_value {
            Value::String(kind) => vec![kind],
            Value::Array(kinds) => kinds
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| tool_error(tool, "input schema type must contain only strings"))?,
            _ => {
                return Err(tool_error(
                    tool,
                    "input schema type must be a string or an array of strings",
                ))
            }
        };
        if !kinds.iter().any(|kind| type_matches(kind, value)) {
            return Err(tool_error(
                tool,
                format!("{path} must be of type {}", kinds.join("|")),
            ));
        }
    }

    if let Some(allowed) = schema.get("enum") {
        let allowed = allowed
            .as_array()
            .ok_or_else(|| tool_error(tool, "input schema enum must be an array"))?;
        if !allowed.iter().any(|candidate| candidate == value) {
            return Err(tool_error(
                tool,
                format!("{path} must be one of the allowed values"),
            ));
        }
    }

    if let Some(constant) = schema.get("const") {
        if constant != value {
            return Err(tool_error(
                tool,
                format!("{path} must equal the allowed constant"),
            ));
        }
    }

    match value {
        Value::Object(map) => {
            if let Some(required) = schema.get("required") {
                let required = required
                    .as_array()
                    .ok_or_else(|| tool_error(tool, "input schema required must be an array"))?;
                for field in required {
                    let field = field.as_str().ok_or_else(|| {
                        tool_error(tool, "input schema required must contain strings")
                    })?;
                    if !map.contains_key(field) {
                        return Err(tool_error(
                            tool,
                            format!("missing required argument '{field}'"),
                        ));
                    }
                }
            }

            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (name, value) in map {
                    if let Some(property_schema) = properties.get(name) {
                        validate_value(tool, property_schema, value, &format!("{path}.{name}"))?;
                    }
                }
            }

            match schema.get("additionalProperties") {
                None | Some(Value::Bool(true)) => {}
                Some(Value::Bool(false)) => {
                    let properties = schema
                        .get("properties")
                        .and_then(Value::as_object)
                        .ok_or_else(|| {
                            tool_error(tool, "additionalProperties=false requires properties")
                        })?;
                    for name in map.keys() {
                        if !properties.contains_key(name) {
                            return Err(tool_error(tool, format!("unknown argument '{name}'")));
                        }
                    }
                }
                Some(Value::Object(property_schema)) => {
                    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                        for (name, value) in map {
                            if !properties.contains_key(name) {
                                validate_value(
                                    tool,
                                    &Value::Object(property_schema.clone()),
                                    value,
                                    &format!("{path}.{name}"),
                                )?;
                            }
                        }
                    } else {
                        for (name, value) in map {
                            validate_value(
                                tool,
                                &Value::Object(property_schema.clone()),
                                value,
                                &format!("{path}.{name}"),
                            )?;
                        }
                    }
                }
                Some(_) => {
                    return Err(tool_error(
                        tool,
                        "input schema additionalProperties must be a boolean or schema",
                    ))
                }
            }

            if let Some(limit) = schema
                .get("minProperties")
                .and_then(as_non_negative_integer)
            {
                if map.len() < limit as usize {
                    return Err(tool_error(
                        tool,
                        format!("{path} must contain at least {limit} properties"),
                    ));
                }
            }
            if let Some(limit) = schema
                .get("maxProperties")
                .and_then(as_non_negative_integer)
            {
                if map.len() > limit as usize {
                    return Err(tool_error(
                        tool,
                        format!("{path} must contain at most {limit} properties"),
                    ));
                }
            }
        }
        Value::Array(items) => {
            if let Some(items_schema) = schema.get("items") {
                match items_schema {
                    Value::Object(schema) => {
                        for (index, item) in items.iter().enumerate() {
                            validate_value(
                                tool,
                                &Value::Object(schema.clone()),
                                item,
                                &format!("{path}[{index}]"),
                            )?;
                        }
                    }
                    Value::Array(schemas) => {
                        for (index, (item, schema)) in items.iter().zip(schemas).enumerate() {
                            validate_value(tool, schema, item, &format!("{path}[{index}]"))?;
                        }
                    }
                    _ => {
                        return Err(tool_error(
                            tool,
                            "input schema items must be a schema or an array of schemas",
                        ))
                    }
                }
            }
            if let Some(limit) = schema.get("minItems").and_then(as_non_negative_integer) {
                if items.len() < limit as usize {
                    return Err(tool_error(
                        tool,
                        format!("{path} must contain at least {limit} items"),
                    ));
                }
            }
            if let Some(limit) = schema.get("maxItems").and_then(as_non_negative_integer) {
                if items.len() > limit as usize {
                    return Err(tool_error(
                        tool,
                        format!("{path} must contain at most {limit} items"),
                    ));
                }
            }
            if schema
                .get("uniqueItems")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                for (left, right) in items.iter().enumerate() {
                    if items[left + 1..].iter().any(|candidate| candidate == right) {
                        return Err(tool_error(
                            tool,
                            format!("{path} must not contain duplicate items"),
                        ));
                    }
                }
            }
        }
        Value::String(text) => {
            if let Some(limit) = schema.get("minLength").and_then(as_non_negative_integer) {
                if text.chars().count() < limit as usize {
                    return Err(tool_error(
                        tool,
                        format!("{path} is shorter than {limit} characters"),
                    ));
                }
            }
            if let Some(limit) = schema.get("maxLength").and_then(as_non_negative_integer) {
                if text.chars().count() > limit as usize {
                    return Err(tool_error(
                        tool,
                        format!("{path} is longer than {limit} characters"),
                    ));
                }
            }
            if let Some(pattern) = schema.get("pattern").and_then(Value::as_str) {
                let regex = regex::Regex::new(pattern).map_err(|_| {
                    tool_error(
                        tool,
                        "input schema pattern is not a valid regular expression",
                    )
                })?;
                if !regex.is_match(text) {
                    return Err(tool_error(
                        tool,
                        format!("{path} does not match the required pattern"),
                    ));
                }
            }
        }
        Value::Number(number) => {
            let value = number
                .as_f64()
                .ok_or_else(|| tool_error(tool, format!("{path} is out of range")))?;
            if let Some(limit) = schema.get("minimum").and_then(Value::as_f64) {
                if value < limit {
                    return Err(tool_error(tool, format!("{path} must be at least {limit}")));
                }
            }
            if let Some(limit) = schema.get("maximum").and_then(Value::as_f64) {
                if value > limit {
                    return Err(tool_error(tool, format!("{path} must be at most {limit}")));
                }
            }
            if let Some(limit) = schema.get("exclusiveMinimum").and_then(Value::as_f64) {
                if value <= limit {
                    return Err(tool_error(
                        tool,
                        format!("{path} must be greater than {limit}"),
                    ));
                }
            }
            if let Some(limit) = schema.get("exclusiveMaximum").and_then(Value::as_f64) {
                if value >= limit {
                    return Err(tool_error(
                        tool,
                        format!("{path} must be less than {limit}"),
                    ));
                }
            }
            if let Some(step) = schema.get("multipleOf").and_then(Value::as_f64) {
                if step > 0.0 {
                    let quotient = value / step;
                    let tolerance = 1e-9 * quotient.abs().max(1.0);
                    if (quotient - quotient.round()).abs() > tolerance {
                        return Err(tool_error(
                            tool,
                            format!("{path} must be a multiple of {step}"),
                        ));
                    }
                }
            }
        }
        Value::Bool(_) | Value::Null => {}
    }

    Ok(())
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => {
            value.as_i64().is_some()
                || value.as_u64().is_some()
                || value.as_f64().is_some_and(|number| number.fract() == 0.0)
        }
        _ => false,
    }
}

/// Substitute `{placeholder}` tokens in a single argument with validated values.
pub fn substitute(argument: &str, arguments: &Map<String, Value>, tool: &str) -> Result<String> {
    let mut result = String::new();
    let mut rest = argument;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(end) = after.find('}') {
            let name = &after[1..end];
            if is_placeholder_name(name) {
                let value = arguments
                    .get(name)
                    .ok_or_else(|| tool_error(tool, format!("missing argument '{name}'")))?;
                result.push_str(&value_to_command_string(value, tool, name)?);
                rest = &after[end + 1..];
                continue;
            }
        }
        result.push('{');
        rest = &rest[start + 1..];
    }
    result.push_str(rest);
    Ok(result)
}

fn value_to_command_string(value: &Value, tool: &str, name: &str) -> Result<String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        _ => Err(tool_error(
            tool,
            format!("argument '{name}' must be a string, number, or boolean to use in the command"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SCHEMA: &str = r#"{
        "type": "object",
        "properties": {
            "env": {"type": "string", "enum": ["staging", "production"]},
            "count": {"type": "integer", "minimum": 1, "maximum": 10},
            "tag": {"type": "string", "minLength": 1, "maxLength": 8, "pattern": "^[a-z0-9-]+$"},
            "tags": {"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": 3, "uniqueItems": true},
            "flag": {"type": "boolean"},
            "ratio": {"type": "number", "minimum": 0, "maximum": 1, "multipleOf": 0.5}
        },
        "required": ["env", "count", "tag", "tags", "flag", "ratio"],
        "additionalProperties": false
    }"#;

    fn spec() -> CustomToolSpec {
        CustomToolSpec::new(
            "deploy",
            "Deploy an environment",
            "./scripts/deploy.sh {env} {count} {tag} {flag} {ratio}",
            SCHEMA,
        )
        .expect("valid spec")
    }

    #[test]
    fn parses_valid_command_and_schema() {
        let parsed = CustomToolSpec::new(
            "deploy",
            "Deploy",
            "./scripts/deploy.sh \"{env}\" '{tag}'",
            r#"{"type":"object","properties":{"env":{"type":"string"},"tag":{"type":"string"}},"required":["env","tag"],"additionalProperties":false}"#,
        )
        .unwrap();
        assert_eq!(parsed.argv(), &["./scripts/deploy.sh", "{env}", "{tag}"]);
    }

    #[test]
    fn rejects_invalid_names_and_descriptions() {
        assert!(CustomToolSpec::new("", "d", "cmd", valid_schema()).is_err());
        assert!(CustomToolSpec::new("bad name", "d", "cmd", valid_schema()).is_err());
        assert!(CustomToolSpec::new("1tool", "  ", "cmd", valid_schema()).is_err());
        assert!(CustomToolSpec::new("tool", "", "cmd", valid_schema()).is_err());
        assert!(CustomToolSpec::new("tool", "d", "   ", valid_schema()).is_err());
    }

    #[test]
    fn rejects_unbalanced_or_empty_commands() {
        assert!(CustomToolSpec::new("tool", "d", "echo \"unclosed", valid_schema()).is_err());
        assert!(CustomToolSpec::new("tool", "d", "", valid_schema()).is_err());
    }

    #[test]
    fn rejects_malformed_or_non_object_schemas() {
        assert!(CustomToolSpec::new("tool", "d", "cmd", "not json").is_err());
        assert!(CustomToolSpec::new("tool", "d", "cmd", "[]").is_err());
        assert!(CustomToolSpec::new("tool", "d", "cmd", "{}").is_err());
        assert!(CustomToolSpec::new("tool", "d", "cmd", r#"{"type":"string"}"#).is_err());
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd",
            r#"{"type":"object","properties":{},"required":[]}"#
        )
        .is_ok());
    }

    #[test]
    fn rejects_unsupported_schema_keywords() {
        let schema = r#"{
            "type": "object",
            "properties": {"x": {"type": "string", "oneOf": [{"const": "a"}]}},
            "required": ["x"]
        }"#;
        let error = CustomToolSpec::new("tool", "d", "cmd {x}", schema).unwrap_err();
        assert!(error
            .to_string()
            .contains("unsupported JSON Schema keyword 'oneOf'"));
    }

    #[test]
    fn rejects_unknown_or_optional_placeholders() {
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd {missing}",
            r#"{"type":"object","properties":{"env":{"type":"string"}},"required":["env"]}"#
        )
        .is_err());
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd {env}",
            r#"{"type":"object","properties":{"env":{"type":"string"}},"required":[]}"#
        )
        .is_err());
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd {env}",
            r#"{"type":"object","properties":{"other":{"type":"string"}},"required":["other"]}"#
        )
        .is_err());
    }

    #[test]
    fn rejects_object_placeholders() {
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd {value}",
            r#"{"type":"object","properties":{"value":{"type":"object"}},"required":["value"]}"#
        )
        .is_err());
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd {value}",
            r#"{"type":"object","properties":{"value":{"type":"array"}},"required":["value"]}"#
        )
        .is_err());
        assert!(CustomToolSpec::new(
            "tool",
            "d",
            "cmd {value}",
            r#"{"type":"object","properties":{"value":{"type":["string","object"]}},"required":["value"]}"#
        )
        .is_err());
    }

    #[test]
    fn validates_supported_schema_subset() {
        let spec = spec();
        let valid = json!({
            "env": "staging",
            "count": 3,
            "tag": "a-b",
            "tags": ["x", "y"],
            "flag": true,
            "ratio": 0.5
        });
        validate_input(&spec, &valid).unwrap();

        let mut missing = valid.as_object().unwrap().clone();
        missing.remove("count");
        let error = validate_input(&spec, &Value::Object(missing)).unwrap_err();
        assert!(error
            .to_string()
            .contains("missing required argument 'count'"));

        let wrong_type =
            json!({"env": 1, "count": 3, "tag": "a", "tags": ["x"], "flag": true, "ratio": 0.5});
        assert!(validate_input(&spec, &wrong_type).is_err());

        let unknown = json!({
            "env": "staging",
            "count": 3,
            "tag": "a",
            "tags": ["x"],
            "flag": true,
            "ratio": 0.5,
            "extra": true
        });
        assert!(validate_input(&spec, &unknown).is_err());

        let bad_tag = json!({"env": "staging", "count": 3, "tag": "A", "tags": ["x"], "flag": true, "ratio": 0.5});
        assert!(validate_input(&spec, &bad_tag).is_err());

        let bad_items = json!({"env": "staging", "count": 3, "tag": "a", "tags": ["x", "x"], "flag": true, "ratio": 0.5});
        assert!(validate_input(&spec, &bad_items).is_err());

        let bad_ratio = json!({"env": "staging", "count": 3, "tag": "a", "tags": ["x"], "flag": true, "ratio": 0.25});
        assert!(validate_input(&spec, &bad_ratio).is_err());

        let integer = json!({"env": "staging", "count": 3.0, "tag": "a", "tags": ["x"], "flag": true, "ratio": 0.5});
        assert!(validate_input(&spec, &integer).is_ok());
    }

    #[test]
    fn validates_additional_properties_schema_and_numeric_bounds() {
        let schema = r#"{
            "type": "object",
            "properties": {
                "value": {"type": "number", "exclusiveMinimum": 0, "exclusiveMaximum": 10},
                "label": {"type": "string", "minLength": 2, "maxLength": 4},
                "items": {"type": "array", "items": [{"type": "string"}, {"type": "integer"}]},
                "flag": {"type": "boolean"}
            },
            "required": ["value", "label", "items", "flag"],
            "additionalProperties": {"type": "boolean"}
        }"#;
        let spec = CustomToolSpec::new("tool", "d", "cmd {value} {label} {flag}", schema).unwrap();
        validate_input(
            &spec,
            &json!({"value": 1, "label": "ab", "items": ["x", 2], "flag": true, "extra": true}),
        )
        .unwrap();
        assert!(validate_input(
            &spec,
            &json!({"value": 0, "label": "ab", "items": ["x", 2], "flag": true, "extra": true})
        )
        .is_err());
        assert!(validate_input(
            &spec,
            &json!({"value": 10, "label": "ab", "items": ["x", 2], "flag": true, "extra": true})
        )
        .is_err());
        assert!(validate_input(
            &spec,
            &json!({"value": 1, "label": "a", "items": ["x", 2], "flag": true, "extra": true})
        )
        .is_err());
        assert!(validate_input(
            &spec,
            &json!({"value": 1, "label": "ab", "items": [2, "x"], "flag": true, "extra": true})
        )
        .is_err());
        assert!(validate_input(
            &spec,
            &json!({"value": 1, "label": "ab", "items": ["x", 2], "flag": true, "extra": "no"})
        )
        .is_err());
    }

    #[test]
    fn validates_object_bounds_and_pattern() {
        let schema = r#"{
            "type": "object",
            "properties": {
                "items": {"type": "object", "minProperties": 1, "maxProperties": 2},
                "email": {"type": "string", "pattern": "^[^@]+@[^@]+$"}
            },
            "required": ["items", "email"]
        }"#;
        let spec = CustomToolSpec::new("tool", "d", "cmd {email}", schema).unwrap();
        validate_input(&spec, &json!({"items": {"a": 1}, "email": "a@b"})).unwrap();
        assert!(validate_input(&spec, &json!({"items": {}, "email": "a@b"})).is_err());
        assert!(validate_input(
            &spec,
            &json!({"items": {"a": 1, "b": 2, "c": 3}, "email": "a@b"})
        )
        .is_err());
        assert!(
            validate_input(&spec, &json!({"items": {"a": 1}, "email": "not-an-email"})).is_err()
        );
    }

    #[test]
    fn substitutes_values_without_resplitting() {
        let spec = CustomToolSpec::new(
            "tool",
            "d",
            "cmd \"{value}\" {count}",
            r#"{"type":"object","properties":{"value":{"type":"string"},"count":{"type":"integer"}},"required":["value","count"]}"#,
        )
        .unwrap();
        let arguments = serde_json::json!({"value": "hello world", "count": 2});
        let substituted =
            substitute(&spec.argv()[1], arguments.as_object().unwrap(), "tool").unwrap();
        assert_eq!(substituted, "hello world");
        assert_eq!(spec.argv()[2], "{count}");
        assert_eq!(
            substitute("{count}", arguments.as_object().unwrap(), "tool").unwrap(),
            "2"
        );
    }

    #[test]
    fn rejects_object_or_array_values_in_placeholders() {
        let error = substitute(
            "{value}",
            serde_json::json!({"value": {"a": 1}}).as_object().unwrap(),
            "tool",
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("must be a string, number, or boolean"));
    }

    fn valid_schema() -> &'static str {
        r#"{"type":"object","properties":{},"required":[]}"#
    }
}
