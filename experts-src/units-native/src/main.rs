//! units: ACP v1 server (JSON lines on stdin/stdout), native.
//!   units.convert {"texts": [...]} -> {"conversions": [{value, from, to, result, answer} | {abstain, reason}, ...]}

use units::convert;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const COMPONENT: &str = "units";
const CAPABILITY: &str = "units.convert";
const MAX_BATCH: usize = 256;

/// Version reported in `hello`: the one in `component.json` in the working directory (the
/// Core starts components in their version directory). Falls back to the crate version.
fn component_version() -> String {
    std::fs::read_to_string("component.json")
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|m| m.get("version").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

struct AcpError {
    code: &'static str,
    message: String,
}

fn fail(code: &'static str, message: impl Into<String>) -> AcpError {
    AcpError { code, message: message.into() }
}

fn rss_mb() -> Value {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Counters {
            cb: u32,
            faults: u32,
            peak_ws: usize,
            ws: usize,
            rest: [usize; 6],
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(p: isize, c: *mut Counters, cb: u32) -> i32;
        }
        // SAFETY: zeroed POD struct with cb set; pseudo-handle of this process.
        unsafe {
            let mut c: Counters = std::mem::zeroed();
            c.cb = std::mem::size_of::<Counters>() as u32;
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0 {
                return json!((c.ws as f64 / 1048576.0 * 10.0).round() / 10.0);
            }
        }
        Value::Null
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|t| t.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok()))
            .map(|kb| json!((kb / 1024.0 * 10.0).round() / 10.0))
            .unwrap_or(Value::Null)
    }
}

struct Server {
    loaded: bool,
}

impl Server {
    fn convert(&mut self, input: &Value) -> Result<Value, AcpError> {
        let texts = input
            .get("texts")
            .and_then(Value::as_array)
            .filter(|a| a.iter().all(Value::is_string))
            .ok_or_else(|| fail("INVALID_INPUT", r#"expected {"texts": [string, ...]}"#))?;
        if texts.len() > MAX_BATCH {
            return Err(fail("INVALID_INPUT", format!("batch too large ({} > {MAX_BATCH})", texts.len())));
        }
        self.loaded = true;
        let conversions: Vec<Value> = texts
            .iter()
            .map(|t| match convert(t.as_str().unwrap()) {
                Some(c) => c.to_json(),
                None => json!({"abstain": true, "reason": "no quantity with a known unit"}),
            })
            .collect();
        Ok(json!({"conversions": conversions}))
    }

    fn handle(&mut self, req: &Value) -> Result<Value, AcpError> {
        match req.get("op").and_then(Value::as_str) {
            Some("hello") => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": [CAPABILITY]})),
            Some("health") => Ok(json!({"status": if self.loaded { "ready" } else { "idle" }, "loaded": self.loaded, "rss_mb": rss_mb()})),
            Some("load") => {
                self.loaded = true;
                Ok(json!({"loaded": true, "load_ms": 0.0}))
            }
            Some("unload") => {
                self.loaded = false;
                Ok(json!({"loaded": false}))
            }
            Some("invoke") => {
                if req.get("capability").and_then(Value::as_str) != Some(CAPABILITY) {
                    return Err(fail("UNKNOWN_CAPABILITY", format!("unknown capability: {}", req.get("capability").unwrap_or(&Value::Null))));
                }
                self.convert(req.get("input").unwrap_or(&Value::Null))
            }
            Some("shutdown") => Ok(json!({})),
            other => Err(fail("BAD_REQUEST", format!("unknown op: {}", other.unwrap_or("<missing>")))),
        }
    }
}

fn main() {
    let mut server = Server { loaded: false };
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (resp, quit) = match serde_json::from_str::<Value>(trimmed) {
            Err(e) => (json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": format!("invalid JSON: {e}"), "retryable": false}}), false),
            Ok(req) if !req.is_object() => (json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": "request must be a JSON object", "retryable": false}}), false),
            Ok(req) => {
                let id = req.get("id").cloned().unwrap_or(Value::Null);
                let quit = req.get("op").and_then(Value::as_str) == Some("shutdown");
                let r = match server.handle(&req) {
                    Ok(v) => json!({"id": id, "ok": true, "result": v}),
                    Err(e) => json!({"id": id, "ok": false, "error": {"code": e.code, "message": e.message, "retryable": false}}),
                };
                (r, quit)
            }
        };
        if writeln!(out, "{resp}").and_then(|_| out.flush()).is_err() || quit {
            break;
        }
    }
}
