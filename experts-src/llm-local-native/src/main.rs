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

#[derive(Debug)]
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
    runtime_variant: String,
    cpu_fallback: bool,
    /// The adapter the running server last computed a prompt under. llama.cpp caches prompt
    /// KV across requests by token ids alone, so a cached prompt computed with one LoRA scale
    /// must never be reused for another: the answer would be computed with the wrong weights.
    last_adapter: Option<String>,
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

fn parse_runtime_settings(state: &Value) -> (String, u32) {
    let variant = state
        .get("runtime_variant")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("cpu")
        .to_string();
    let gpu_layers = state.get("gpu_layers").and_then(Value::as_u64).unwrap_or(0) as u32;
    (variant, gpu_layers)
}

fn should_pass_ngl(variant: &str, gpu_layers: u32) -> Option<u32> {
    if variant == "cuda" && gpu_layers > 0 {
        Some(gpu_layers)
    } else {
        None
    }
}

fn fallback_server_plan(state: &Value, variant: &str) -> Option<(String, u32)> {
    if variant != "cuda" {
        return None;
    }
    if let Some(cpu) = state.get("cpu_server").and_then(Value::as_str).filter(|p| PathBuf::from(p).is_file()) {
        return Some((cpu.to_string(), 0));
    }
    state
        .get("server")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| (s.to_string(), 0))
}

fn start_with(state: &Value, server: &str, variant: &str, gpu_layers: u32, cpu_fallback: bool) -> Result<Loaded, AcpError> {
    let s = |k: &str| state.get(k).and_then(Value::as_str).map(String::from);
    let (Some(model), Some(path)) = (s("model"), s("path")) else {
        return Err(fail("NOT_READY", "active model state is incomplete; run: aurioun models pull"));
    };
    if !PathBuf::from(&path).is_file() {
        return Err(fail("NOT_READY", format!("model file missing: {path}; run: aurioun models pull {model}")));
    }
    if !PathBuf::from(server).is_file() {
        return Err(fail("NOT_READY", format!("llama.cpp server missing: {server}; run: aurioun models pull {model}")));
    }
    let ctx = state.get("context").and_then(Value::as_u64).unwrap_or(4096);
    let threads = state.get("threads").and_then(Value::as_u64).unwrap_or(2).max(1);
    let port = free_port().map_err(|e| fail("INTERNAL", format!("no free port: {e}")))?;
    let mut cmd = Command::new(server);
    cmd.args(["-m", &path, "--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["-c", &ctx.to_string(), "-t", &threads.to_string(), "-np", "1"])
        // --no-repack: llama.cpp otherwise keeps a second, repacked copy of the weights
        // next to the memory-mapped file. Measured with granite-3.1-1b-a400m on an
        // i5-12400F: 1.63 GB -> 1.04 GB resident, 86 -> 88 tokens/s.
        .args(["--jinja", "--no-webui", "--no-repack"]);
    let ngl = should_pass_ngl(variant, gpu_layers);
    if let Some(n) = ngl {
        cmd.args(["-ngl", &n.to_string(), "-lv", "4"]);
    }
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
    if let Some(dir) = PathBuf::from(server).parent() {
        cmd.current_dir(dir);
    }
    // The server's own logs go to our stderr, which the Core writes to data/logs/llm-local.log.
    cmd.stdin(Stdio::null()).stdout(Stdio::from(std::io::stderr())).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let device = if ngl.is_some() { "gpu" } else { "cpu" };
    eprintln!(
        "[llm-local] starting {server} for {model} on port {port} (variant {variant}, -ngl {}, device {device}, ctx {ctx}, {threads} threads, {} adapters)",
        ngl.unwrap_or(0),
        adapters.len()
    );
    let child = cmd.spawn().map_err(|e| fail("NOT_READY", format!("cannot start {server}: {e}")))?;
    let mut loaded = Loaded {
        child,
        port,
        model,
        adapters,
        runtime_variant: variant.to_string(),
        cpu_fallback,
        last_adapter: None,
    };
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

fn start(state: &Value) -> Result<Loaded, AcpError> {
    let Some(server) = state.get("server").and_then(Value::as_str).map(String::from) else {
        return Err(fail("NOT_READY", "active model state is incomplete; run: aurioun models pull"));
    };
    let (variant, gpu_layers) = parse_runtime_settings(state);
    match start_with(state, &server, &variant, gpu_layers, false) {
        Ok(loaded) => Ok(loaded),
        Err(err) => {
            if let Some((fb_server, fb_ngl)) = fallback_server_plan(state, &variant) {
                eprintln!(
                    "[llm-local] cpu-fallback: {variant} server failed during load ({}); restarting CPU variant ({fb_server}, -ngl {fb_ngl})",
                    err.message
                );
                start_with(state, &fb_server, "cpu-fallback", fb_ngl, true)
            } else {
                Err(err)
            }
        }
    }
}

#[cfg(windows)]
fn handle_rss_mb(h: isize) -> Option<f64> {
    #[repr(C)]
    struct MemCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        rest: [usize; 6],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn K32GetProcessMemoryInfo(h: isize, c: *mut MemCounters, cb: u32) -> i32;
    }
    // SAFETY: zeroed POD struct with cb set; caller supplies a valid process handle.
    unsafe {
        let mut c: MemCounters = std::mem::zeroed();
        c.cb = std::mem::size_of::<MemCounters>() as u32;
        (K32GetProcessMemoryInfo(h, &mut c, c.cb) != 0).then(|| c.working_set as f64 / 1048576.0)
    }
}

#[cfg(windows)]
fn pid_rss_mb(pid: u32) -> Option<f64> {
    const QUERY_LIMITED: u32 = 0x1000;
    const VM_READ: u32 = 0x0010;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn CloseHandle(h: isize) -> i32;
    }
    // SAFETY: handle opened and closed here.
    unsafe {
        let h = OpenProcess(QUERY_LIMITED | VM_READ, 0, pid);
        if h == 0 {
            return None;
        }
        let rss = handle_rss_mb(h);
        CloseHandle(h);
        rss
    }
}

#[cfg(windows)]
fn self_rss_mb() -> Option<f64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
    }
    // SAFETY: pseudo-handle of the current process requires no CloseHandle.
    handle_rss_mb(unsafe { GetCurrentProcess() })
}

#[cfg(not(windows))]
fn pid_rss_mb(pid: u32) -> Option<f64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    text.lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|kb| kb / 1024.0)
}

#[cfg(not(windows))]
fn self_rss_mb() -> Option<f64> {
    pid_rss_mb(std::process::id())
}

fn round_tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn parse_completion_response(v: &Value, model: &str, elapsed: f64) -> Result<Value, AcpError> {
    if !v.is_object() {
        return Err(fail("INTERNAL", "non-object JSON from the model server"));
    }
    let choice = v
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .filter(|c| c.is_object())
        .ok_or_else(|| fail("INTERNAL", "model server response missing choices"))?;
    let text = choice["message"]["content"].as_str().unwrap_or("").trim().to_string();
    let completion = v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
    let tps = v["timings"]["predicted_per_second"]
        .as_f64()
        .unwrap_or(if elapsed > 0.0 { completion as f64 / elapsed } else { 0.0 });
    Ok(json!({
        "text": text,
        "model": model,
        "finish_reason": choice["finish_reason"],
        "tokens": {"prompt": v["usage"]["prompt_tokens"], "completion": completion},
        "tokens_per_s": round_tenth(tps),
    }))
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
        if !state.is_object() {
            return Err(fail("NOT_READY", format!("{}: active model state must be a JSON object", path.display())));
        }
        self.loaded = Some(start(&state)?);
        Ok((t0.elapsed().as_secs_f64() * 1000.0).round())
    }

    fn generate(&mut self, input: &Value, deadline: Duration) -> Result<Value, AcpError> {
        if !input.is_object() {
            return Err(fail("INVALID_INPUT", "input must be a JSON object"));
        }
        let mut messages: Vec<Value> = Vec::new();
        match input.get("system") {
            None | Some(Value::Null) => {}
            Some(Value::String(sys)) => messages.push(json!({"role": "system", "content": sys})),
            _ => return Err(fail("INVALID_INPUT", "'system' must be a string")),
        }
        match (input.get("messages").and_then(Value::as_array), input.get("prompt").and_then(Value::as_str)) {
            (Some(ms), _) if !ms.is_empty() => {
                for m in ms {
                    let role = m.get("role").and_then(Value::as_str).unwrap_or("");
                    if !m.is_object() || !["system", "user", "assistant"].contains(&role) || !m.get("content").is_some_and(Value::is_string) {
                        return Err(fail("INVALID_INPUT", "each message needs role system/user/assistant and string content"));
                    }
                    messages.push(json!({"role": role, "content": m["content"]}));
                }
            }
            (_, Some(p)) if !p.trim().is_empty() => messages.push(json!({"role": "user", "content": p})),
            _ => return Err(fail("INVALID_INPUT", "give a non-empty 'prompt' or 'messages'")),
        }
        let want_adapter = match input.get("adapter") {
            None | Some(Value::Null) => None,
            Some(Value::String(w)) => Some(w.as_str()),
            _ => return Err(fail("INVALID_INPUT", "'adapter' must be a string")),
        };
        let max_tokens = input.get("max_tokens").and_then(Value::as_u64).unwrap_or(256).clamp(1, 4096);
        let temperature = input.get("temperature").and_then(Value::as_f64).unwrap_or(0.3).clamp(0.0, 2.0);
        self.load()?;
        let l = self.loaded.as_mut().expect("loaded");
        let mut body = json!({"messages": messages, "max_tokens": max_tokens, "temperature": temperature, "stream": false});
        if !l.adapters.is_empty() {
            if let Some(w) = want_adapter {
                if !l.adapters.iter().any(|a| a == w) {
                    return Err(fail("INVALID_INPUT", format!("unknown adapter '{w}'; available: {}", l.adapters.join(", "))));
                }
            }
            body["lora"] = Value::Array(
                l.adapters.iter().enumerate().map(|(i, a)| json!({"id": i, "scale": if Some(a.as_str()) == want_adapter { 1.0 } else { 0.0 }})).collect(),
            );
            // A prompt computed under one LoRA scale must not be reused from the prompt cache for
            // another: llama.cpp keys that cache on token ids alone, so a request answered with
            // the base weights would poison the next adapter request with the same prompt (and
            // vice versa). The cache is turned off only for the request that switches adapter.
            let want = want_adapter.map(|s| s.to_string());
            if l.last_adapter != want {
                body["cache_prompt"] = json!(false);
                l.last_adapter = want;
            }
        } else if let Some(w) = want_adapter {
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
        let mut resp = parse_completion_response(&v, &l.model, elapsed)?;
        resp["runtime_variant"] = json!(l.runtime_variant);
        resp["cpu_fallback"] = json!(l.cpu_fallback);
        Ok(resp)
    }
}

fn handle(srv: &mut Server, req: &Value) -> Result<Value, AcpError> {
    if !req.is_object() {
        return Err(fail("BAD_REQUEST", "request must be a JSON object"));
    }
    match req.get("op").and_then(Value::as_str).unwrap_or("") {
        "hello" => Ok(json!({"component": COMPONENT, "version": component_version(), "protocol": 1, "capabilities": [CAPABILITY]})),
        "health" => {
            let alive = srv.loaded.as_mut().is_some_and(|l| l.child.try_wait().ok().flatten().is_none());
            if !alive {
                srv.loaded = None;
            }
            let rss_mb = srv
                .loaded
                .as_ref()
                .and_then(|l| pid_rss_mb(l.child.id()))
                .or_else(self_rss_mb)
                .map(round_tenth);
            Ok(json!({
                "status": if alive { "ready" } else { "idle" },
                "loaded": alive,
                "rss_mb": rss_mb,
                "model": srv.loaded.as_ref().map(|l| l.model.clone()),
                "runtime_variant": srv.loaded.as_ref().map(|l| l.runtime_variant.clone()),
                "cpu_fallback": srv.loaded.as_ref().is_some_and(|l| l.cpu_fallback),
            }))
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
        if !req.is_object() {
            let _ = writeln!(out, "{}", json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": "request must be a JSON object", "retryable": false}}));
            let _ = out.flush();
            continue;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dechunk_decodes_chunks_extensions_and_handles_malformed_inputs() {
        assert_eq!(dechunk(b"5\r\nhello\r\n0\r\n\r\n"), b"hello");
        assert_eq!(dechunk(b"5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), b"hello world");
        assert_eq!(dechunk(b"0\r\n\r\n"), b"");
        assert_eq!(dechunk(b"a\r\ntruncated"), b"");
        assert_eq!(dechunk(b"zz\r\nhi\r\n0\r\n\r\n"), b"");
    }

    #[test]
    fn health_reports_expected_json_shape_and_live_rss() {
        let mut srv = Server { loaded: None };
        let h = handle(&mut srv, &json!({"id": 1, "op": "health"})).unwrap();
        assert_eq!(h["status"], "idle");
        assert_eq!(h["loaded"], false);
        assert!(h["model"].is_null());
        assert!(h["rss_mb"].as_f64().is_some_and(|mb| mb > 0.0));
        assert!(pid_rss_mb(std::process::id()).is_some_and(|mb| mb > 0.0));
    }

    #[test]
    fn invalid_request_and_non_object_guards_reject_cleanly() {
        let mut srv = Server { loaded: None };

        for bad in [json!([1, 2, 3]), json!("text"), json!(42), Value::Null] {
            let e = handle(&mut srv, &bad).unwrap_err();
            assert_eq!(e.code, "BAD_REQUEST");
        }

        let unknown_op = handle(&mut srv, &json!({"id": 2, "op": "bogus"})).unwrap_err();
        assert_eq!(unknown_op.code, "BAD_REQUEST");

        let unknown_cap = handle(&mut srv, &json!({"id": 3, "op": "invoke", "capability": "other.cap", "input": {}})).unwrap_err();
        assert_eq!(unknown_cap.code, "UNKNOWN_CAPABILITY");

        let non_obj_input = handle(&mut srv, &json!({"id": 4, "op": "invoke", "capability": "text.generate", "input": ["bad"]})).unwrap_err();
        assert_eq!(non_obj_input.code, "INVALID_INPUT");

        let empty_prompt = handle(&mut srv, &json!({"id": 5, "op": "invoke", "capability": "text.generate", "input": {"prompt": "  "}})).unwrap_err();
        assert_eq!(empty_prompt.code, "INVALID_INPUT");

        let bad_role = handle(&mut srv, &json!({"id": 6, "op": "invoke", "capability": "text.generate", "input": {"messages": [{"role": "tool", "content": "x"}]}})).unwrap_err();
        assert_eq!(bad_role.code, "INVALID_INPUT");

        let bad_sys = handle(&mut srv, &json!({"id": 7, "op": "invoke", "capability": "text.generate", "input": {"prompt": "hi", "system": 99}})).unwrap_err();
        assert_eq!(bad_sys.code, "INVALID_INPUT");
    }

    #[test]
    fn parse_completion_response_rejects_non_object_and_extracts_valid() {
        assert_eq!(parse_completion_response(&json!([]), "m", 1.0).unwrap_err().code, "INTERNAL");
        assert_eq!(parse_completion_response(&json!({"choices": []}), "m", 1.0).unwrap_err().code, "INTERNAL");

        let ok = parse_completion_response(
            &json!({
                "choices": [{"message": {"content": "  bonjour  "}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 5, "completion_tokens": 2},
                "timings": {"predicted_per_second": 40.26}
            }),
            "granite",
            0.05,
        )
        .unwrap();
        assert_eq!(ok["text"], "bonjour");
        assert_eq!(ok["model"], "granite");
        assert_eq!(ok["finish_reason"], "stop");
        assert_eq!(ok["tokens_per_s"], 40.3);
    }

    #[test]
    fn runtime_settings_and_ngl_decision_preserve_old_state_compatibility() {
        // Old active.json without runtime_variant or gpu_layers -> CPU / 0
        let old_state = json!({"model": "granite-3.1-1b-a400m", "path": "m.gguf", "server": "s.exe"});
        assert_eq!(parse_runtime_settings(&old_state), ("cpu".to_string(), 0));
        assert_eq!(should_pass_ngl("cpu", 0), None);
        assert_eq!(should_pass_ngl("cpu", 99), None);

        let cuda_state = json!({"runtime_variant": "cuda", "gpu_layers": 99, "server": "cuda.exe"});
        assert_eq!(parse_runtime_settings(&cuda_state), ("cuda".to_string(), 99));
        assert_eq!(should_pass_ngl("cuda", 99), Some(99));
        assert_eq!(should_pass_ngl("cuda", 0), None);

        assert_eq!(fallback_server_plan(&old_state, "cpu"), None);
        assert_eq!(fallback_server_plan(&cuda_state, "cuda"), Some(("cuda.exe".to_string(), 0)));
    }
}
