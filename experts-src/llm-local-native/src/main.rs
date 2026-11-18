//! llm-local: ACP v1 language-model component.
//!
//! It does not choose or download a model: the Core does (`aurioun models ...`) and writes
//! `models/active.json`, whose path arrives in `AURIOUN_MODEL_STATE`. On `load` this
//! component starts the llama.cpp server named there on a free 127.0.0.1 port, with the
//! model and any LoRA adapters, and waits until it is healthy. The server is a child
//! process, so it lives in this component's Job Object: when the Core stops or kills the
//! component, the model goes with it. `unload` stops the server and frees the model.
//!
//!   text.generate {"prompt": "..."} or {"messages": [{"role", "content"}...]},
//!                 optional "system", "max_tokens", "temperature", "adapter"
//!   -> {"text", "model", "finish_reason", "tokens": {"prompt", "completion"}, "tokens_per_s"}

use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const COMPONENT: &str = "llm-local";
const CAPABILITY: &str = "text.generate";
const LOAD_TIMEOUT: Duration = Duration::from_secs(170);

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
    retryable: bool,
}

fn fail(code: &'static str, message: impl Into<String>) -> AcpError {
    AcpError { code, message: message.into(), retryable: code == "INTERNAL" }
}

// ---- minimal HTTP/1.1 client for the local server ------------------------------------

struct HttpResponse {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> std::io::Result<HttpResponse> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2))?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(Duration::from_secs(10)))?;
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        payload.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(payload.as_bytes())?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| std::io::Error::other("malformed HTTP response"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut body = raw[split + 4..].to_vec();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        body = dechunk(&body);
    }
    Ok(HttpResponse { status, body: String::from_utf8_lossy(&body).to_string() })
}

fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = b.windows(2).position(|w| w == b"\r\n") else { break };
        let size = usize::from_str_radix(String::from_utf8_lossy(&b[..eol]).split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
        b = &b[eol + 2..];
        if size == 0 || b.len() < size {
            break;
        }
        out.extend_from_slice(&b[..size]);
        b = &b[(size + 2).min(b.len())..];
    }
    out
}

// ---- the model server -----------------------------------------------------------------

struct Loaded {
    child: Child,
    port: u16,
    model: String,
    adapters: Vec<String>,
}

impl Drop for Loaded {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn state_path() -> PathBuf {
    std::env::var_os("AURIOUN_MODEL_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../../../data/models/active.json"))
}

fn free_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

fn start(state: &Value) -> Result<Loaded, AcpError> {
    let s = |k: &str| state.get(k).and_then(Value::as_str).map(String::from);
    let (Some(model), Some(path), Some(server)) = (s("model"), s("path"), s("server")) else {
        return Err(fail("NOT_READY", "active model state is incomplete; run: aurioun models pull"));
    };
    if !PathBuf::from(&path).is_file() {
        return Err(fail("NOT_READY", format!("model file missing: {path}; run: aurioun models pull {model}")));
    }
    if !PathBuf::from(&server).is_file() {
        return Err(fail("NOT_READY", format!("llama.cpp server missing: {server}; run: aurioun models pull {model}")));
    }
    let ctx = state.get("context").and_then(Value::as_u64).unwrap_or(4096);
    let threads = state.get("threads").and_then(Value::as_u64).unwrap_or(2).max(1);
    let port = free_port().map_err(|e| fail("INTERNAL", format!("no free port: {e}")))?;
    let mut cmd = Command::new(&server);
    cmd.args(["-m", &path, "--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["-c", &ctx.to_string(), "-t", &threads.to_string(), "-np", "1"])
        // --no-repack: llama.cpp otherwise keeps a second, repacked copy of the weights
        // next to the memory-mapped file. Measured with granite-3.1-1b-a400m on an
        // i5-12400F: 1.63 GB -> 1.04 GB resident, 86 -> 88 tokens/s.
        .args(["--jinja", "--no-webui", "--no-repack"]);
    let mut adapters = Vec::new();
    let mut files = Vec::new();
    for a in state.get("adapters").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(id), Some(p)) = (a.get("id").and_then(Value::as_str), a.get("path").and_then(Value::as_str)) {
            files.push(p.to_string());
            adapters.push(id.to_string());
        }
    }
    if !adapters.is_empty() {
        // Loaded once (in this order, so request ids match), applied per request with scale
        // 1 for the chosen adapter and 0 for the others.
        cmd.args(["--lora", &files.join(","), "--lora-init-without-apply"]);
    }
    if let Some(dir) = PathBuf::from(&server).parent() {
        cmd.current_dir(dir);
    }
    // The server's own logs go to our stderr, which the Core writes to data/logs/llm-local.log.
    cmd.stdin(Stdio::null()).stdout(Stdio::from(std::io::stderr())).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    eprintln!("[llm-local] starting {server} for {model} on port {port} (ctx {ctx}, {threads} threads, {} adapters)", adapters.len());
    let child = cmd.spawn().map_err(|e| fail("NOT_READY", format!("cannot start {server}: {e}")))?;
    let mut loaded = Loaded { child, port, model, adapters };
    let t0 = Instant::now();
    loop {
        if let Ok(Some(status)) = loaded.child.try_wait() {
            return Err(fail("NOT_READY", format!("llama.cpp server exited during load ({status}); see data/logs/llm-local.log")));
        }
        if let Ok(r) = http(port, "GET", "/health", None, Duration::from_secs(5)) {
            if r.status == 200 {
                return Ok(loaded);
            }
        }
        if t0.elapsed() > LOAD_TIMEOUT {
            return Err(fail("NOT_READY", format!("model did not become ready in {} s", LOAD_TIMEOUT.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

struct Server {
    loaded: Option<Loaded>,
}

impl Server {
    fn load(&mut self) -> Result<f64, AcpError> {
        if let Some(l) = self.loaded.as_mut() {
            if l.child.try_wait().ok().flatten().is_none() {
                return Ok(0.0);
            }
            self.loaded = None; // the server died: start it again
        }
        let t0 = Instant::now();
        let path = state_path();
        let text = std::fs::read_to_string(&path)
            .map_err(|_| fail("NOT_READY", format!("no language model chosen yet ({} missing); run: aurioun models pull", path.display())))?;
        let state: Value = serde_json::from_str(&text).map_err(|e| fail("NOT_READY", format!("{}: {e}", path.display())))?;
        self.loaded = Some(start(&state)?);
        Ok((t0.elapsed().as_secs_f64() * 1000.0).round())
    }

    fn generate(&mut self, input: &Value, deadline: Duration) -> Result<Value, AcpError> {
        let mut messages: Vec<Value> = Vec::new();
        if let Some(sys) = input.get("system").and_then(Value::as_str) {
            messages.push(json!({"role": "system", "content": sys}));
        }
        match (input.get("messages").and_then(Value::as_array), input.get("prompt").and_then(Value::as_str)) {
            (Some(ms), _) if !ms.is_empty() => {
                for m in ms {
                    let role = m.get("role").and_then(Value::as_str).unwrap_or("");
                    if !["system", "user", "assistant"].contains(&role) || !m.get("content").is_some_and(Value::is_string) {
                        return Err(fail("INVALID_INPUT", "each message needs role system/user/assistant and string content"));
                    }
                    messages.push(json!({"role": role, "content": m["content"]}));
                }
            }
            (_, Some(p)) if !p.trim().is_empty() => messages.push(json!({"role": "user", "content": p})),
            _ => return Err(fail("INVALID_INPUT", "give a non-empty 'prompt' or 'messages'")),
        }
        let max_tokens = input.get("max_tokens").and_then(Value::as_u64).unwrap_or(256).clamp(1, 4096);
        let temperature = input.get("temperature").and_then(Value::as_f64).unwrap_or(0.3).clamp(0.0, 2.0);
        self.load()?;
        let l = self.loaded.as_ref().expect("loaded");
        let mut body = json!({"messages": messages, "max_tokens": max_tokens, "temperature": temperature, "stream": false});
        if !l.adapters.is_empty() {
            let want = input.get("adapter").and_then(Value::as_str);
            if let Some(w) = want {
                if !l.adapters.iter().any(|a| a == w) {
                    return Err(fail("INVALID_INPUT", format!("unknown adapter '{w}'; available: {}", l.adapters.join(", "))));
                }
            }
            body["lora"] = Value::Array(
                l.adapters.iter().enumerate().map(|(i, a)| json!({"id": i, "scale": if Some(a.as_str()) == want { 1.0 } else { 0.0 }})).collect(),
            );
        } else if let Some(w) = input.get("adapter").and_then(Value::as_str) {
            return Err(fail("INVALID_INPUT", format!("adapter '{w}' requested but the active model has none")));
        }
        let t0 = Instant::now();
        let r = http(l.port, "POST", "/v1/chat/completions", Some(&body), deadline)
            .map_err(|e| fail("INTERNAL", format!("language model request failed: {e}")))?;
        let elapsed = t0.elapsed().as_secs_f64();
        if r.status != 200 {
            return Err(fail("INTERNAL", format!("language model answered HTTP {}: {}", r.status, r.body.chars().take(300).collect::<String>())));
        }
        let v: Value = serde_json::from_str(&r.body).map_err(|e| fail("INTERNAL", format!("bad JSON from the model server: {e}")))?;
        let choice = &v["choices"][0];
        let text = choice["message"]["content"].as_str().unwrap_or("").trim().to_string();
        let completion = v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
        let tps = v["timings"]["predicted_per_second"].as_f64().unwrap_or(if elapsed > 0.0 { completion as f64 / elapsed } else { 0.0 });
        Ok(json!({
            "text": text,
            "model": l.model,
            "finish_reason": choice["finish_reason"],
            "tokens": {"prompt": v["usage"]["prompt_tokens"], "completion": completion},
            "tokens_per_s": (tps * 10.0).round() / 10.0,
        }))
    }
}

fn handle(srv: &mut Server, req: &Value) -> Result<Value, AcpError> {
    match req.get("op").and_then(Value::as_str).unwrap_or("") {
        "hello" => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": [CAPABILITY]})),
        "health" => {
            let alive = srv.loaded.as_mut().is_some_and(|l| l.child.try_wait().ok().flatten().is_none());
            Ok(json!({"status": if alive { "ready" } else { "idle" }, "loaded": alive, "rss_mb": Value::Null,
                      "model": srv.loaded.as_ref().map(|l| l.model.clone())}))
        }
        "load" => srv.load().map(|ms| json!({"loaded": true, "load_ms": ms})),
        "unload" => {
            srv.loaded = None;
            Ok(json!({"loaded": false}))
        }
        "invoke" => {
            let cap = req.get("capability").and_then(Value::as_str).unwrap_or("");
            if cap != CAPABILITY {
                return Err(fail("UNKNOWN_CAPABILITY", format!("unknown capability '{cap}'")));
            }
            let deadline = Duration::from_millis(req.get("deadline_ms").and_then(Value::as_u64).unwrap_or(170_000));
            srv.generate(req.get("input").unwrap_or(&Value::Null), deadline)
        }
        other => Err(fail("BAD_REQUEST", format!("unknown op '{other}'"))),
    }
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut srv = Server { loaded: None };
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
        if req.get("op").and_then(Value::as_str) == Some("shutdown") {
            srv.loaded = None;
            let _ = writeln!(out, "{}", json!({"id": id, "ok": true, "result": {}}));
            let _ = out.flush();
            return;
        }
        let resp = match handle(&mut srv, &req) {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err(e) => json!({"id": id, "ok": false, "error": {"code": e.code, "message": e.message, "retryable": e.retryable}}),
        };
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
}
