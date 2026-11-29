//! tools: ACP v1 server (JSON lines on stdin/stdout). Nothing to load: every capability is
//! code, so `load` is instant and the process stays a few MB.

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use tools::{datetime, jsonv, table};

const COMPONENT: &str = "tools";
const CAPS: &[&str] = &["datetime.resolve", "table.read", "json.validate", "file.extract", "file.info"];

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

/// One path (`path`) or several (`paths`), bounded.
fn input_paths(input: &Value) -> Result<Vec<String>, (&'static str, String)> {
    if let Some(a) = input.get("paths").and_then(Value::as_array) {
        if a.len() > 64 {
            return Err(("INVALID_INPUT", "'paths' must contain at most 64 files".to_string()));
        }
        return a
            .iter()
            .map(|p| p.as_str().map(String::from).ok_or(("INVALID_INPUT", "'paths' must contain strings".to_string())))
            .collect();
    }
    input
        .get("path")
        .and_then(Value::as_str)
        .map(|p| vec![p.to_string()])
        .ok_or(("INVALID_INPUT", "'path' or 'paths' is required".to_string()))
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
        "file.extract" => {
            let grant = acp::Grant::from_env();
            let paths = input_paths(input)?;
            let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(20_000).clamp(1, 200_000) as usize;
            let mut out = Vec::new();
            for p in paths {
                let resolved = grant.readable(&p).map_err(|e| ("INVALID_INPUT", e.message))?;
                let mut v = table::extract(&resolved, limit).map_err(|e| ("INVALID_INPUT", e))?;
                v["name"] = json!(resolved.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.clone()));
                v["source"] = json!(p);
                out.push(v);
            }
            Ok(json!({"files": out}))
        }
        "file.info" => {
            let grant = acp::Grant::from_env();
            let mut out = Vec::new();
            for p in input_paths(input)? {
                match grant.readable(&p) {
                    Ok(resolved) => {
                        let md = std::fs::metadata(&resolved).map_err(|e| ("INVALID_INPUT", e.to_string()))?;
                        out.push(json!({
                            "name": resolved.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.clone()),
                            "source": p,
                            "path": resolved.display().to_string(),
                            "extension": resolved.extension().map(|e| e.to_string_lossy().to_lowercase()),
                            "bytes": md.len(),
                            "readable": true
                        }));
                    }
                    Err(e) => out.push(json!({"name": p, "readable": false, "error": e.message})),
                }
            }
            Ok(json!({"files": out}))
        }
        other => Err(("UNKNOWN_CAPABILITY", format!("unknown capability '{other}'"))),
    }
}

struct ToolsServer {
    loaded: bool,
    version: String,
}

impl ToolsServer {
    fn new() -> Self {
        Self { loaded: false, version: component_version() }
    }

    fn handle(&mut self, req: &Value) -> (Value, bool) {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let op = req.get("op").and_then(Value::as_str).unwrap_or("");
        let res: Result<Value, (&str, String)> = match op {
            "hello" => Ok(json!({"component": COMPONENT, "version": self.version, "protocol": 1, "capabilities": CAPS})),
            "health" => Ok(json!({"status": if self.loaded { "ready" } else { "idle" }, "loaded": self.loaded, "rss_mb": null})),
            "load" => {
                self.loaded = true;
                Ok(json!({"loaded": true, "load_ms": 0}))
            }
            "unload" => {
                self.loaded = false;
                Ok(json!({"loaded": false}))
            }
            "invoke" => {
                let cap = req.get("capability").and_then(Value::as_str).unwrap_or("");
                if !CAPS.contains(&cap) {
                    Err(("UNKNOWN_CAPABILITY", format!("unknown capability '{cap}'")))
                } else {
                    match invoke(cap, req.get("input").unwrap_or(&Value::Null)) {
                        Ok(r) => {
                            self.loaded = true;
                            Ok(r)
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            "shutdown" => {
                self.loaded = false;
                return (json!({"id": id, "ok": true, "result": {}}), true);
            }
            other => Err(("BAD_REQUEST", format!("unknown op '{other}'"))),
        };
        let resp = match res {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err((code, message)) => json!({"id": id, "ok": false, "error": {"code": code, "message": message, "retryable": false}}),
        };
        (resp, false)
    }
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut server = ToolsServer::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str::<Value>(&line) {
            Ok(v) if v.is_object() => v,
            Ok(_) => {
                let _ = writeln!(out, "{}", json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": "request must be a JSON object", "retryable": false}}));
                let _ = out.flush();
                continue;
            }
            Err(e) => {
                let _ = writeln!(out, "{}", json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": format!("not JSON: {e}"), "retryable": false}}));
                let _ = out.flush();
                continue;
            }
        };
        let (resp, should_exit) = server.handle(&req);
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
        if should_exit {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_after_hello_load_unload_and_lazy_invoke_state() {
        let mut s = ToolsServer::new();

        // After hello, component must still report unloaded / idle (ACP lazy_after_hello)
        let (hello, exit) = s.handle(&json!({"id": 1, "op": "hello", "protocol": 1}));
        assert!(!exit);
        assert_eq!(hello["ok"], true);
        assert_eq!(hello["result"]["component"], "tools");

        let (h1, _) = s.handle(&json!({"id": 2, "op": "health"}));
        assert_eq!(h1["result"]["loaded"], false);
        assert_eq!(h1["result"]["status"], "idle");

        // Error paths (unknown cap, invalid input, bad op) MUST leave component unloaded
        let (bad_cap, _) = s.handle(&json!({"id": 20, "op": "invoke", "capability": "no.such.cap", "input": {}}));
        assert_eq!(bad_cap["ok"], false);
        assert_eq!(bad_cap["error"]["code"], "UNKNOWN_CAPABILITY");
        assert_eq!(s.handle(&json!({"id": 21, "op": "health"})).0["result"]["loaded"], false);

        // Explicit load transitions loaded -> true
        let (ld, _) = s.handle(&json!({"id": 3, "op": "load"}));
        assert_eq!(ld["ok"], true);
        assert_eq!(ld["result"]["loaded"], true);
        let (h2, _) = s.handle(&json!({"id": 4, "op": "health"}));
        assert_eq!(h2["result"]["loaded"], true);
        assert_eq!(h2["result"]["status"], "ready");

        // Unload transitions loaded -> false
        let (unld, _) = s.handle(&json!({"id": 5, "op": "unload"}));
        assert_eq!(unld["ok"], true);
        assert_eq!(unld["result"]["loaded"], false);
        let (h3, _) = s.handle(&json!({"id": 6, "op": "health"}));
        assert_eq!(h3["result"]["loaded"], false);
        assert_eq!(h3["result"]["status"], "idle");

        // Invoking a capability while unloaded lazily sets loaded -> true
        let (inv, _) = s.handle(&json!({
            "id": 7,
            "op": "invoke",
            "capability": "datetime.resolve",
            "input": {"texts": ["tomorrow"], "now": "2026-11-19"}
        }));
        assert_eq!(inv["ok"], true);
        assert_eq!(inv["result"]["dates"][0]["date"], "2026-11-20");
        let (h4, _) = s.handle(&json!({"id": 8, "op": "health"}));
        assert_eq!(h4["result"]["loaded"], true);
        assert_eq!(h4["result"]["status"], "ready");

        // Shutdown signals clean exit
        let (sd, should_exit) = s.handle(&json!({"id": 9, "op": "shutdown"}));
        assert!(should_exit);
        assert_eq!(sd["ok"], true);
    }
}
