//! text-encoder: ACP v1 server (JSON lines on stdin/stdout), native, no Python.
//!   text.embed   {"texts": [...]} -> {"embeddings": [[f32; dim], ...], "dim": n}  (L2-normalised)
//!   text.intent  {"texts": [...], "with_embedding"?: bool} -> {"predictions": [{"intent", "confidence", "ranked", "embedding"?}]}

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;
use text_encoder::Encoder;

const COMPONENT: &str = "text-encoder";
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
const MAX_BATCH: usize = 64;
const MAX_CHARS: usize = 20_000;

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
        Value::Null
    }
}

struct Server {
    dir: PathBuf,
    model: Option<Encoder>,
}

impl Server {
    fn load(&mut self) -> Result<f64, AcpError> {
        if self.model.is_some() {
            return Ok(0.0);
        }
        let t0 = Instant::now();
        self.model = Some(Encoder::load(&self.dir).map_err(|e| fail("NOT_READY", e))?);
        Ok((t0.elapsed().as_secs_f64() * 1e4).round() / 10.0)
    }

    fn texts<'a>(&self, input: &'a Value) -> Result<Vec<&'a str>, AcpError> {
        let arr = input
            .get("texts")
            .and_then(Value::as_array)
            .filter(|a| a.iter().all(Value::is_string))
            .ok_or_else(|| fail("INVALID_INPUT", r#"expected {"texts": [string, ...]}"#))?;
        if arr.len() > MAX_BATCH {
            return Err(fail("INVALID_INPUT", format!("batch too large ({} > {MAX_BATCH})", arr.len())));
        }
        let texts: Vec<&str> = arr.iter().map(|t| t.as_str().unwrap()).collect();
        if texts.iter().any(|t| t.chars().count() > MAX_CHARS) {
            return Err(fail("INVALID_INPUT", format!("text longer than {MAX_CHARS} characters")));
        }
        Ok(texts)
    }

    fn handle(&mut self, req: &Value) -> Result<Value, AcpError> {
        match req.get("op").and_then(Value::as_str) {
            Some("hello") => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": ["text.embed", "text.intent"]})),
            Some("health") => Ok(json!({"status": if self.model.is_some() { "ready" } else { "idle" }, "loaded": self.model.is_some(),
                                        "rss_mb": rss_mb(), "kernels": self.model.as_ref().map(|m| m.level.name())})),
            Some("load") => Ok(json!({"loaded": true, "load_ms": self.load()?})),
            Some("unload") => {
                self.model = None;
                Ok(json!({"loaded": false}))
            }
            Some("invoke") => {
                let input = req.get("input").unwrap_or(&Value::Null);
                match req.get("capability").and_then(Value::as_str) {
                    Some("text.embed") => {
                        let texts = self.texts(input)?;
                        self.load()?;
                        let m = self.model.as_ref().unwrap();
                        let embs: Vec<Vec<f32>> = texts.iter().map(|t| m.embed(t)).collect();
                        Ok(json!({"embeddings": embs, "dim": m.hidden, "model_version": m.model_version}))
                    }
                    Some("text.intent") => {
                        let texts = self.texts(input)?;
                        self.load()?;
                        let m = self.model.as_ref().unwrap();
                        if m.intents.is_none() {
                            return Err(fail("NOT_READY", "this model has no intent head"));
                        }
                        // {"with_embedding": true} also returns each text's L2-normalised
                        // embedding, so a caller needing both pays for one encoder pass.
                        let with_embedding = input.get("with_embedding").and_then(Value::as_bool).unwrap_or(false);
                        let preds: Vec<Value> = texts
                            .iter()
                            .map(|t| {
                                let e = m.embed(t);
                                let p = m.intent_from_embedding(&e).unwrap();
                                let mut v = json!({"intent": p.label, "confidence": (p.confidence as f64 * 1e4).round() / 1e4,
                                       "ranked": p.ranked.iter().take(3).map(|(l, c)| json!({"intent": l, "p": (*c as f64 * 1e4).round() / 1e4})).collect::<Vec<_>>()});
                                if with_embedding {
                                    v["embedding"] = json!(e);
                                }
                                v
                            })
                            .collect();
                        Ok(json!({"predictions": preds, "model_version": m.model_version}))
                    }
                    other => Err(fail("UNKNOWN_CAPABILITY", format!("unknown capability: {}", other.unwrap_or("<missing>")))),
                }
            }
            Some("shutdown") => Ok(json!({})),
            other => Err(fail("BAD_REQUEST", format!("unknown op: {}", other.unwrap_or("<missing>")))),
        }
    }
}

fn main() {
    let dir = std::env::var_os("AURIOUN_MODEL_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("model"));
    let mut server = Server { dir, model: None };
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
