//! tools: ACP v1 server (JSON lines on stdin/stdout). Nothing to load: every capability is
//! code, so `load` is instant and the process stays a few MB.

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use tools::{datetime, jsonv, table};

const COMPONENT: &str = "tools";
const CAPS: &[&str] = &["datetime.resolve", "table.read", "json.validate"];

fn component_version() -> String {
    std::fs::read_to_string("component.json")
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|m| m.get("version").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| tools::VERSION.to_string())
}

fn texts(input: &Value) -> Result<Vec<String>, (&'static str, String)> {
    let a = input.get("texts").and_then(Value::as_array).ok_or(("INVALID_INPUT", "'texts' must be an array of strings".to_string()))?;
    a.iter().map(|t| t.as_str().map(String::from).ok_or(("INVALID_INPUT", "'texts' must contain strings".to_string()))).collect()
}

fn invoke(cap: &str, input: &Value) -> Result<Value, (&'static str, String)> {
    match cap {
        "datetime.resolve" => {
            let now = input.get("now").and_then(Value::as_str);
            Ok(json!({"dates": texts(input)?.iter().map(|t| datetime::resolve(t, now)).collect::<Vec<_>>()}))
        }
        "table.read" => {
            let path = input.get("path").and_then(Value::as_str).ok_or(("INVALID_INPUT", "'path' is required".to_string()))?;
            // The same folders as every component: permissions.fs_read, granted by the Core.
            let p = acp::Grant::from_env().readable(path).map_err(|e| ("INVALID_INPUT", e.message))?;
            let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(200).clamp(1, 5000) as usize;
            table::read(&p, input.get("sheet").and_then(Value::as_str), limit).map_err(|e| ("INVALID_INPUT", e))
        }
        "json.validate" => jsonv::run(input).map_err(|e| ("INVALID_INPUT", e)),
        other => Err(("UNKNOWN_CAPABILITY", format!("unknown capability '{other}'"))),
    }
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(out, "{}", json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": format!("not JSON: {e}"), "retryable": false}}));
                let _ = out.flush();
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let op = req.get("op").and_then(Value::as_str).unwrap_or("");
        let res: Result<Value, (&str, String)> = match op {
            "hello" => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": CAPS})),
            "health" => Ok(json!({"status": "ready", "loaded": true, "rss_mb": null})),
            "load" => Ok(json!({"loaded": true, "load_ms": 0})),
            "unload" => Ok(json!({"loaded": true})),
            "invoke" => invoke(req.get("capability").and_then(Value::as_str).unwrap_or(""), req.get("input").unwrap_or(&Value::Null)),
            "shutdown" => {
                let _ = writeln!(out, "{}", json!({"id": id, "ok": true, "result": {}}));
                let _ = out.flush();
                return;
            }
            other => Err(("BAD_REQUEST", format!("unknown op '{other}'"))),
        };
        let resp = match res {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err((code, message)) => json!({"id": id, "ok": false, "error": {"code": code, "message": message, "retryable": false}}),
        };
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
}
