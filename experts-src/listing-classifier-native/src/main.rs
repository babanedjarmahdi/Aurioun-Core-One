//! listing-classifier 2.0.0: ACP v1 server (JSON lines on stdin/stdout), native, no Python.
//! The model directory defaults to `model/` under the working directory (the Core starts
//! components with their version directory as working directory).

use listing_classifier::Classifier;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

const COMPONENT: &str = "listing-classifier";
/// Version reported in `hello`: the one in `component.json` in the working directory (the
/// Core starts components in their version directory), so a model-only update can reuse
/// the same binary. Falls back to the crate version.
fn component_version() -> String {
    std::fs::read_to_string("component.json")
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|m| m.get("version").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}
const CAPABILITY: &str = "listing.classify";
const MAX_BATCH: usize = 256;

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
    model_dir: PathBuf,
    model: Option<Classifier>,
}

impl Server {
    fn load(&mut self) -> Result<f64, AcpError> {
        if self.model.is_some() {
            return Ok(0.0);
        }
        let t0 = Instant::now();
        let m = Classifier::load(&self.model_dir).map_err(|e| fail("NOT_READY", e))?;
        self.model = Some(m);
        Ok((t0.elapsed().as_secs_f64() * 1e4).round() / 10.0)
    }

    fn classify(&mut self, input: &Value) -> Result<Value, AcpError> {
        let texts = input
            .get("texts")
            .and_then(Value::as_array)
            .filter(|a| a.iter().all(Value::is_string))
            .ok_or_else(|| fail("INVALID_INPUT", r#"expected {"texts": [string, ...]}"#))?;
        if texts.len() > MAX_BATCH {
            return Err(fail("INVALID_INPUT", format!("batch too large ({} > {MAX_BATCH})", texts.len())));
        }
        self.load()?;
        let m = self.model.as_ref().unwrap();
        let strs: Vec<&str> = texts.iter().map(|t| t.as_str().unwrap()).collect();
        let batch = m.predict_batch(&strs);
        let mut preds = Vec::with_capacity(texts.len());
        for (text, p) in strs.iter().zip(batch) {
            let mut item = serde_json::Map::new();
            let mut primary = 1.0f32;
            for (task, probs) in m.tasks.iter().zip(&p.probs) {
                let (k, &best) = probs.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
                if task.name == "property_type" {
                    primary = best;
                }
                item.insert(task.name.clone(), json!({"label": task.labels[k], "confidence": (best as f64 * 1e4).round() / 1e4}));
            }
            item.insert("abstain".into(), json!(primary < m.abstain_threshold || text.trim().is_empty()));
            preds.push(Value::Object(item));
        }
        Ok(json!({"predictions": preds, "model_version": m.model_version}))
    }

    fn handle(&mut self, req: &Value) -> Result<Value, AcpError> {
        match req.get("op").and_then(Value::as_str) {
            Some("hello") => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": [CAPABILITY]})),
            Some("health") => Ok(json!({
                "status": if self.model.is_some() { "ready" } else { "idle" },
                "loaded": self.model.is_some(),
                "rss_mb": rss_mb(),
                "kernels": self.model.as_ref().map(|m| m.level.name()),
            })),
            Some("load") => Ok(json!({"loaded": true, "load_ms": self.load()?})),
            Some("unload") => {
                self.model = None;
                Ok(json!({"loaded": false}))
            }
            Some("invoke") => {
                if req.get("capability").and_then(Value::as_str) != Some(CAPABILITY) {
                    return Err(fail("UNKNOWN_CAPABILITY", format!("unknown capability: {}", req.get("capability").unwrap_or(&Value::Null))));
                }
                self.classify(req.get("input").unwrap_or(&Value::Null))
            }
            Some("shutdown") => Ok(json!({})),
            other => Err(fail("BAD_REQUEST", format!("unknown op: {}", other.unwrap_or("<missing>")))),
        }
    }
}

fn main() {
    let model_dir = std::env::var_os("AURIOUN_MODEL_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("model"));
    let mut server = Server { model_dir, model: None };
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
        if writeln!(out, "{resp}").and_then(|_| out.flush()).is_err() {
            break;
        }
        if quit {
            break;
        }
    }
}
