//! Minimal JSON Schema validator for the subset used in manifests:
//! `type`, `required`, `properties`, `items`, `maxItems`, `minItems`, `enum`.
//! Unknown keywords are ignored (never treated as failures).

use serde_json::Value;

pub fn validate(schema: &Value, value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    check(schema, value, "$", &mut errors);
    errors
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.as_i64().is_some() || v.as_u64().is_some(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn check(schema: &Value, v: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(s) = schema.as_object() else { return };
    if errors.len() > 20 {
        return; // enough to explain the failure
    }
    match s.get("type") {
        Some(Value::String(t)) if !type_ok(t, v) => {
            errors.push(format!("{path}: expected {t}"));
            return;
        }
        Some(Value::Array(ts)) if !ts.iter().any(|t| t.as_str().map_or(false, |t| type_ok(t, v))) => {
            errors.push(format!("{path}: type not allowed"));
            return;
        }
        _ => {}
    }
    if let Some(Value::Array(options)) = s.get("enum") {
        if !options.contains(v) {
            errors.push(format!("{path}: value not in enum"));
        }
    }
    if let Some(obj) = v.as_object() {
        if let Some(Value::Array(req)) = s.get("required") {
            for r in req.iter().filter_map(|r| r.as_str()) {
                if !obj.contains_key(r) {
                    errors.push(format!("{path}: missing required field '{r}'"));
                }
            }
        }
        if let Some(Value::Object(props)) = s.get("properties") {
            for (k, sub) in props {
                if let Some(child) = obj.get(k) {
                    check(sub, child, &format!("{path}.{k}"), errors);
                }
            }
        }
    }
    if let Some(arr) = v.as_array() {
        if let Some(max) = s.get("maxItems").and_then(|m| m.as_u64()) {
            if arr.len() as u64 > max {
                errors.push(format!("{path}: more than {max} items"));
            }
        }
        if let Some(min) = s.get("minItems").and_then(|m| m.as_u64()) {
            if (arr.len() as u64) < min {
                errors.push(format!("{path}: fewer than {min} items"));
            }
        }
        if let Some(items) = s.get("items") {
            for (i, item) in arr.iter().enumerate() {
                check(items, item, &format!("{path}[{i}]"), errors);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "required": ["texts"],
            "properties": {"texts": {"type": "array", "maxItems": 2, "items": {"type": "string"}},
                           "mode": {"enum": ["a", "b"]}}
        })
    }

    #[test]
    fn accepts_valid() {
        assert!(validate(&schema(), &json!({"texts": ["x"], "mode": "a"})).is_empty());
    }

    #[test]
    fn reports_each_violation() {
        assert_eq!(validate(&schema(), &json!([])), vec!["$: expected object"]);
        assert_eq!(validate(&schema(), &json!({})), vec!["$: missing required field 'texts'"]);
        let e = validate(&schema(), &json!({"texts": ["a", 1, "c"], "mode": "z"}));
        assert_eq!(e.len(), 3, "{e:?}");
    }

    #[test]
    fn integer_vs_number() {
        assert!(validate(&json!({"type": "integer"}), &json!(3)).is_empty());
        assert!(!validate(&json!({"type": "integer"}), &json!(3.5)).is_empty());
        assert!(validate(&json!({"type": ["string", "null"]}), &Value::Null).is_empty());
    }

    #[test]
    fn unknown_keywords_are_ignored() {
        assert!(validate(&json!({"format": "email", "x-foo": 1}), &json!("anything")).is_empty());
    }
}
