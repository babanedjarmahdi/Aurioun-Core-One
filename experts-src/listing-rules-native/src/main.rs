//! listing-rules: ACP v1 server (JSON lines on stdin/stdout), native, no Node.
//!   listing.extract {"texts": [...]} -> {"extractions": [{property_type, status, deed_type,
//!   location, area_m2, price_in_million, price_per_meter, phone, confidence}, ...]}

use listing_rules::Rules;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::time::Instant;

const COMPONENT: &str = "listing-rules";
const CAPABILITY: &str = "listing.extract";
const MAX_BATCH: usize = 256;

/// Version reported in `hello`: the one in `component.json` in the working directory (the
/// Core starts components in their version directory). Falls back to the crate version.
fn component_version() -> String {
    std::fs::read_to_string("component.json")
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|m| m.get("version").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| listing_rules::VERSION.to_string())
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
    rules: Option<Rules>,
    model_dir: std::path::PathBuf,
}

impl Server {
    fn load(&mut self) -> Result<f64, AcpError> {
        if self.rules.is_some() {
            return Ok(0.0);
        }
        let t0 = Instant::now();
        // A version with a place table (model/places.json, 2.1.0+) recognises every Algerian
        // wilaya and commune; without one the engine is the exact 1.x JavaScript port.
        let places = self.model_dir.join("places.json");
        let rules = match std::fs::read_to_string(&places) {
            Ok(text) => Rules::with_places(&text).map_err(|e| fail("NOT_READY", e))?,
            Err(_) => Rules::new(),
        };
        // 2.3.0+: the agency vocabulary (model/property-types.json + model/prices.json).
        let lexicon = (std::fs::read_to_string(self.model_dir.join("property-types.json")), std::fs::read_to_string(self.model_dir.join("prices.json")));
        let mut loaded = match lexicon {
            (Ok(types), Ok(prices)) => rules.with_lexicon(&types, &prices).map_err(|e| fail("NOT_READY", e))?,
            _ => rules,
        };
        let promoted_path = self.model_dir.join("promoted-corrections.json");
        if let Ok(promoted_json) = std::fs::read_to_string(&promoted_path) {
            loaded = loaded.with_promoted(&promoted_json).map_err(|e| fail("NOT_READY", e))?;
        }
        self.rules = Some(loaded);
        Ok((t0.elapsed().as_secs_f64() * 1e4).round() / 10.0)
    }

    fn extract(&mut self, input: &Value) -> Result<Value, AcpError> {
        let texts = input
            .get("texts")
            .and_then(Value::as_array)
            .filter(|a| a.iter().all(Value::is_string))
            .ok_or_else(|| fail("INVALID_INPUT", r#"expected {"texts": [string, ...]}"#))?;
        if texts.len() > MAX_BATCH {
            return Err(fail("INVALID_INPUT", format!("batch too large ({} > {MAX_BATCH})", texts.len())));
        }
        self.load()?;
        let rules = self.rules.as_ref().unwrap();
        // 2.5.0: optional `titles`, one per text (null or missing: no title)
        let titles = input.get("titles").and_then(Value::as_array);
        let extractions: Vec<Value> = texts
            .iter()
            .enumerate()
            .map(|(i, t)| rules.extract_titled(t.as_str().unwrap(), titles.and_then(|ts| ts.get(i)).and_then(Value::as_str)).to_json())
            .collect();
        Ok(json!({"extractions": extractions}))
    }

    fn handle(&mut self, req: &Value) -> Result<Value, AcpError> {
        match req.get("op").and_then(Value::as_str) {
            Some("hello") => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": [CAPABILITY]})),
            Some("health") => Ok(json!({"status": if self.rules.is_some() { "ready" } else { "idle" }, "loaded": self.rules.is_some(), "rss_mb": rss_mb()})),
            Some("load") => Ok(json!({"loaded": true, "load_ms": self.load()?})),
            Some("unload") => {
                self.rules = None;
                Ok(json!({"loaded": false}))
            }
            Some("invoke") => {
                if req.get("capability").and_then(Value::as_str) != Some(CAPABILITY) {
                    return Err(fail("UNKNOWN_CAPABILITY", format!("unknown capability: {}", req.get("capability").unwrap_or(&Value::Null))));
                }
                self.extract(req.get("input").unwrap_or(&Value::Null))
            }
            Some("shutdown") => Ok(json!({})),
            other => Err(fail("BAD_REQUEST", format!("unknown op: {}", other.unwrap_or("<missing>")))),
        }
    }
}

fn main() {
    let model_dir = std::env::var_os("AURIOUN_MODEL_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| "model".into());
    let mut server = Server { rules: None, model_dir };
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
