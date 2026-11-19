//! Check a JSON value against a schema, and recover JSON from language-model output
//! (code fences, prose around the object, trailing commas, single-quoted keys).
//!
//! Schema subset: type (string or list), required, properties, additionalProperties
//! (false), items, enum, minimum, maximum, minLength, maxLength, minItems, maxItems.

use serde_json::{json, Value};

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.as_f64().is_some_and(|x| x.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        _ => true,
    }
}

pub fn validate(schema: &Value, v: &Value, path: &str, errors: &mut Vec<String>) {
    let at = if path.is_empty() { "$" } else { path };
    if let Some(t) = schema.get("type") {
        let types: Vec<&str> = match t {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !types.is_empty() && !types.iter().any(|t| type_ok(t, v)) {
            errors.push(format!("{at}: expected {}, got {}", types.join(" or "), kind(v)));
            return;
        }
    }
    if let Some(e) = schema.get("enum").and_then(Value::as_array) {
        if !e.contains(v) {
            errors.push(format!("{at}: {v} is not one of {}", Value::Array(e.clone())));
        }
    }
    if let Some(x) = v.as_f64() {
        if schema.get("minimum").and_then(Value::as_f64).is_some_and(|m| x < m) {
            errors.push(format!("{at}: {x} is below the minimum {}", schema["minimum"]));
        }
        if schema.get("maximum").and_then(Value::as_f64).is_some_and(|m| x > m) {
            errors.push(format!("{at}: {x} is above the maximum {}", schema["maximum"]));
        }
    }
    if let Some(s) = v.as_str() {
        let n = s.chars().count() as u64;
        if schema.get("minLength").and_then(Value::as_u64).is_some_and(|m| n < m) {
            errors.push(format!("{at}: shorter than {}", schema["minLength"]));
        }
        if schema.get("maxLength").and_then(Value::as_u64).is_some_and(|m| n > m) {
            errors.push(format!("{at}: longer than {}", schema["maxLength"]));
        }
    }
    if let Some(o) = v.as_object() {
        for r in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !o.contains_key(r) {
                errors.push(format!("{at}: missing required '{r}'"));
            }
        }
        let props = schema.get("properties").and_then(Value::as_object);
        for (k, val) in o {
            match props.and_then(|p| p.get(k)) {
                Some(s) => validate(s, val, &format!("{at}.{k}"), errors),
                None if schema.get("additionalProperties") == Some(&Value::Bool(false)) => errors.push(format!("{at}: unexpected '{k}'")),
                None => {}
            }
        }
    }
    if let Some(a) = v.as_array() {
        let n = a.len() as u64;
        if schema.get("minItems").and_then(Value::as_u64).is_some_and(|m| n < m) {
            errors.push(format!("{at}: fewer than {} items", schema["minItems"]));
        }
        if schema.get("maxItems").and_then(Value::as_u64).is_some_and(|m| n > m) {
            errors.push(format!("{at}: more than {} items", schema["maxItems"]));
        }
        if let Some(items) = schema.get("items") {
            for (i, x) in a.iter().enumerate() {
                validate(items, x, &format!("{at}[{i}]"), errors);
            }
        }
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The first balanced JSON object or array in `text`, outside strings.
fn first_balanced(text: &str) -> Option<&str> {
    let start = text.find(['{', '['])?;
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, c) in text[start..].char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..start + i + c.len_utf8()]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Parse `text` as JSON, repairing the usual language-model damage. Returns the value and
/// the list of repairs applied (empty = it was valid JSON already).
pub fn recover(text: &str) -> Result<(Value, Vec<&'static str>), String> {
    if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
        return Ok((v, vec![]));
    }
    let mut repairs = Vec::new();
    let mut s = text.trim().to_string();
    if s.contains("```") {
        s = s.split("```").nth(1).map(|b| b.trim_start_matches("json").trim().to_string()).unwrap_or(s);
        repairs.push("removed code fences");
    }
    if let Some(b) = first_balanced(&s) {
        if b.len() != s.len() {
            repairs.push("kept the JSON inside surrounding text");
        }
        s = b.to_string();
    }
    if serde_json::from_str::<Value>(&s).is_err() {
        let re = regex::Regex::new(r",\s*([}\]])").unwrap();
        if re.is_match(&s) {
            s = re.replace_all(&s, "$1").to_string();
            repairs.push("removed trailing commas");
        }
    }
    if serde_json::from_str::<Value>(&s).is_err() && s.contains('\'') && !s.contains('"') {
        s = s.replace('\'', "\"");
        repairs.push("replaced single quotes");
    }
    serde_json::from_str::<Value>(&s).map(|v| (v, repairs)).map_err(|e| format!("not recoverable as JSON: {e}"))
}

/// `json.validate`: {"text": "...", or "value": ..., "schema": {...}}
pub fn run(input: &Value) -> Result<Value, String> {
    let (value, repairs) = match (input.get("value"), input.get("text").and_then(Value::as_str)) {
        (Some(v), _) => (v.clone(), vec![]),
        (None, Some(t)) => match recover(t) {
            Ok(x) => x,
            Err(e) => return Ok(json!({"valid": false, "value": null, "repairs": [], "errors": [e]})),
        },
        _ => return Err("give 'text' (a string) or 'value' (any JSON)".into()),
    };
    let mut errors = Vec::new();
    if let Some(s) = input.get("schema") {
        validate(s, &value, "", &mut errors);
    }
    Ok(json!({"valid": errors.is_empty(), "value": value, "repairs": repairs, "errors": errors}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_model_output() {
        let (v, r) = recover("Here is the JSON:\n```json\n{\"type\": \"منزل\", \"area\": 120,}\n```\nDone.").unwrap();
        assert_eq!(v, json!({"type": "منزل", "area": 120}));
        assert!(r.contains(&"removed trailing commas"));
        assert_eq!(recover("{'a': 1}").unwrap().0, json!({"a": 1}));
        assert!(recover("no json here").is_err());
    }

    #[test]
    fn validates_schema_subset() {
        let schema = json!({"type": "object", "required": ["type", "price"], "additionalProperties": false,
            "properties": {"type": {"enum": ["أرض", "منزل"]}, "price": {"type": ["number", "null"], "minimum": 0}, "tags": {"type": "array", "maxItems": 2}}});
        let r = run(&json!({"value": {"type": "منزل", "price": 1200}, "schema": schema})).unwrap();
        assert_eq!(r["valid"], true);
        let r = run(&json!({"value": {"type": "شاليه", "price": -1, "tags": [1, 2, 3], "x": 0}, "schema": schema})).unwrap();
        assert_eq!(r["errors"].as_array().unwrap().len(), 4);
    }
}
