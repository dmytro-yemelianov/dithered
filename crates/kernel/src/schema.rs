//! Commands: named operations with a JSON Schema per parameter.
//!
//! Port of `modern_dither/api/commands.py`. The kernel validates every call against the
//! command's schema before the owning service sees it, so the UI, hotkeys, scripts and
//! agents all get the same checks and the same error messages.

use serde_json::{json, Map, Value};

use crate::Error;

/// Description of one command a service serves.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub name: String,
    pub description: String,
    /// Parameter name -> JSON Schema subset (`type`, `enum`, `minimum`, `maximum`, `default`).
    pub params: Vec<(String, Value)>,
    pub required: Vec<String>,
    /// False for read-only queries.
    pub mutates: bool,
}

impl CommandSpec {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            params: Vec::new(),
            required: Vec::new(),
            mutates: true,
        }
    }

    /// Adds an optional parameter.
    pub fn param(mut self, name: &str, schema: Value) -> Self {
        self.params.push((name.to_owned(), schema));
        self
    }

    /// Adds a required parameter.
    pub fn arg(mut self, name: &str, schema: Value) -> Self {
        self.required.push(name.to_owned());
        self.param(name, schema)
    }

    pub fn read_only(mut self) -> Self {
        self.mutates = false;
        self
    }

    pub fn schema(&self) -> Value {
        let props: Map<String, Value> = self.params.iter().cloned().collect();
        json!({"type": "object", "properties": props, "required": self.required, "additionalProperties": false})
    }

    pub fn describe(&self) -> Value {
        json!({"name": self.name, "description": self.description, "params": self.schema(), "mutates": self.mutates})
    }

    /// Checks `params` against the schema and fills in defaults. Mirrors `CommandRegistry.prepare`.
    pub fn validate(&self, params: Value) -> Result<Value, Error> {
        let given = match params {
            Value::Null => Map::new(),
            Value::Object(map) => map,
            _ => return Err(Error::invalid("params must be an object")),
        };
        let mut unknown: Vec<&str> =
            given.keys().filter(|k| !self.params.iter().any(|(p, _)| p == *k)).map(String::as_str).collect();
        if !unknown.is_empty() {
            unknown.sort_unstable();
            return Err(Error::invalid(format!("Unknown parameter(s) for {}: {}", self.name, unknown.join(", "))));
        }
        let missing: Vec<&str> = self.required.iter().filter(|r| !given.contains_key(*r)).map(String::as_str).collect();
        if !missing.is_empty() {
            return Err(Error::invalid(format!("Missing parameter(s) for {}: {}", self.name, missing.join(", "))));
        }
        let mut out = Map::new();
        for (key, spec) in &self.params {
            if let Some(value) = given.get(key) {
                check_value(key, value, spec)?;
                out.insert(key.clone(), value.clone());
            } else if let Some(default) = spec.get("default") {
                out.insert(key.clone(), default.clone());
            }
        }
        Ok(Value::Object(out))
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_i64() || n.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn type_matches(expected: &str, v: &Value) -> bool {
    match expected {
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => true,
    }
}

fn fmt_value(v: &Value) -> String {
    match v {
        Value::String(s) => format!("'{s}'"),
        other => other.to_string(),
    }
}

fn check_value(name: &str, value: &Value, spec: &Value) -> Result<(), Error> {
    if let Some(expected) = spec.get("type").and_then(Value::as_str) {
        if !type_matches(expected, value) {
            return Err(Error::invalid(format!("'{name}' must be {expected}, got {}", type_name(value))));
        }
    }
    if let Some(choices) = spec.get("enum").and_then(Value::as_array) {
        if !choices.contains(value) {
            let list: Vec<String> = choices.iter().map(fmt_value).collect();
            return Err(Error::invalid(format!(
                "'{name}' must be one of [{}], got {}",
                list.join(", "),
                fmt_value(value)
            )));
        }
    }
    if let (Some(min), Some(v)) = (spec.get("minimum"), value.as_f64()) {
        if v < min.as_f64().unwrap_or(f64::MIN) {
            return Err(Error::invalid(format!("'{name}' must be >= {min}")));
        }
    }
    if let (Some(max), Some(v)) = (spec.get("maximum"), value.as_f64()) {
        if v > max.as_f64().unwrap_or(f64::MAX) {
            return Err(Error::invalid(format!("'{name}' must be <= {max}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> CommandSpec {
        CommandSpec::new("set_effect", "Toggle an effect")
            .arg("name", json!({"type": "string"}))
            .arg("enabled", json!({"type": "boolean"}))
            .param("strength", json!({"type": "number", "minimum": 0}))
            .param("region", json!({"type": "string", "enum": ["window", "canvas"], "default": "window"}))
    }

    #[test]
    fn fills_defaults_and_keeps_given_values() {
        let v = spec().validate(json!({"name": "scanlines", "enabled": true})).unwrap();
        assert_eq!(v, json!({"name": "scanlines", "enabled": true, "region": "window"}));
    }

    #[test]
    fn rejects_unknown_missing_wrong_type_enum_and_range() {
        let s = spec();
        let err = |p| s.validate(p).unwrap_err().message;
        assert_eq!(
            err(json!({"name": "x", "enabled": true, "zzz": 1, "aaa": 2})),
            "Unknown parameter(s) for set_effect: aaa, zzz"
        );
        assert_eq!(err(json!({"name": "x"})), "Missing parameter(s) for set_effect: enabled");
        assert_eq!(err(json!({"name": 3, "enabled": true})), "'name' must be string, got int");
        assert_eq!(
            err(json!({"name": "x", "enabled": true, "region": "all"})),
            "'region' must be one of ['window', 'canvas'], got 'all'"
        );
        assert_eq!(err(json!({"name": "x", "enabled": true, "strength": -1})), "'strength' must be >= 0");
        assert_eq!(err(json!([1])), "params must be an object");
    }

    #[test]
    fn integer_is_not_boolean_and_number_accepts_int() {
        let s = CommandSpec::new("c", "").arg("n", json!({"type": "integer"})).arg("f", json!({"type": "number"}));
        assert!(s.validate(json!({"n": true, "f": 1})).is_err());
        assert!(s.validate(json!({"n": 2, "f": 1})).is_ok());
        assert!(s.validate(json!({"n": 2.5, "f": 1})).is_err());
    }
}
