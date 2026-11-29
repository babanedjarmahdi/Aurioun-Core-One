//! Management and capability API: HTTP/1.1 + JSON on 127.0.0.1 only, no dependencies.
//!
//! | Method | Path                                   | Body                          |
//! |--------|----------------------------------------|-------------------------------|
//! | GET    | /v1/health                             |                               |
//! | GET    | /v1/status                             |                               |
//! | GET    | /v1/config                             |                               |
//! | GET    | /v1/hardware                           |                               |
//! | GET    | /v1/capabilities                       |                               |
//! | GET    | /v1/components                         |                               |
//! | GET    | /v1/components/{id}                    |                               |
//! | POST   | /v1/components/install                 | {"path": dir, "activate": b}  |
//! | POST   | /v1/components/{id}/activate           | {"version": v}                |
//! | POST   | /v1/components/{id}/rollback           |                               |
//! | POST   | /v1/components/{id}/enable|disable     |                               |
//! | POST   | /v1/components/{id}/load|unload        |                               |
//! | DELETE | /v1/components/{id}/versions/{v}       |                               |
//! | POST   | /v1/diagnose                           |                               |
//! | POST   | /v1/refresh                            |                               |
//! | POST   | /v1/ask                                | {"text": s}                   |
//! | POST   | /v1/invoke                             | {"capability", "input", "component"?} |
//! | POST   | /v1/memory                             | {"text": s}                   |
//! | GET    | /v1/memory?q=...&k=5                   |                               |
//! | GET    | /v1/eval/sets                          |                               |
//! | GET    | /v1/eval/results                       |                               |
//! | POST   | /v1/eval/results                       | {"label": s, "report": {...}} |
//! | GET    | /v1/audit?limit=200                    |                               |
//! | POST   | /v1/shutdown                           |                               |
//!
//! There is no authentication; the socket is bound to loopback only.

use crate::engine::Engine;
use crate::error::{CoreError, ErrorCode, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_REQUEST_LINE: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 32;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Value,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub content_type: Option<String>,
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_safe_file(data_dir: &Path, req_path: &str) -> Option<std::path::PathBuf> {
    let rel = req_path.strip_prefix("/files/")?;
    if rel.is_empty() || rel.starts_with(['/', '\\']) || rel.contains(':') || rel.contains('\0') {
        return None;
    }
    let rel_path = Path::new(rel);
    if !rel_path.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    let base_canon = data_dir.join("files").canonicalize().ok()?;
    let canon = data_dir.join("files").join(rel_path).canonicalize().ok()?;
    (canon.starts_with(&base_canon) && canon.is_file()).then_some(canon)
}

fn read_bounded_line(reader: &mut BufReader<TcpStream>, max_bytes: usize, label: &str) -> Result<String> {
    let mut buf = Vec::new();
    let n = (&mut *reader).take((max_bytes + 1) as u64).read_until(b'\n', &mut buf)?;
    if n > max_bytes || (n == max_bytes && !buf.ends_with(b"\n")) {
        return Err(CoreError::new(ErrorCode::BadRequest, format!("{label} too large")));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn read_request(stream: &mut TcpStream) -> Result<Request> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let line = read_bounded_line(&mut reader, MAX_REQUEST_LINE, "request line")?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_uppercase();
    let target = parts.next().unwrap_or("/").to_string();
    let mut len = 0usize;
    let mut header_count = 0usize;
    let mut header_bytes = 0usize;
    let (mut host, mut origin, mut content_type) = (None, None, None);
    loop {
        let remain = MAX_HEADER_BYTES.saturating_sub(header_bytes);
        if remain == 0 {
            return Err(CoreError::new(ErrorCode::BadRequest, "headers too large"));
        }
        let h = read_bounded_line(&mut reader, remain, "header")?;
        if h.is_empty() || h == "\r\n" || h == "\n" {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADERS {
            return Err(CoreError::new(ErrorCode::BadRequest, "too many headers"));
        }
        header_bytes += h.len();
        if let Some((k, v)) = h.split_once(':') {
            let k = k.trim();
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().map_err(|_| CoreError::new(ErrorCode::BadRequest, "bad Content-Length"))?;
            } else if k.eq_ignore_ascii_case("host") {
                host = Some(v.trim().to_ascii_lowercase());
            } else if k.eq_ignore_ascii_case("origin") {
                origin = Some(v.trim().to_ascii_lowercase());
            } else if k.eq_ignore_ascii_case("content-type") {
                content_type = Some(v.trim().to_ascii_lowercase());
            }
        }
    }
    if len > MAX_BODY {
        return Err(CoreError::new(ErrorCode::BadRequest, "body too large"));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let body = if buf.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice(&buf).map_err(|e| CoreError::new(ErrorCode::BadRequest, format!("body is not JSON: {e}")))?
    };
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    let query = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect();
    Ok(Request { method, path: pct_decode(path), query, body, host, origin, content_type })
}

fn respond(stream: &mut TcpStream, status: u16, body: &Value) {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        text.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(text.as_bytes()));
}

/// The web console (core/web/index.html), compiled into the binary.
const WEB_CONSOLE: &str = include_str!("../web/index.html");

/// Reject requests that a web page on another site could have triggered.
/// - Host must be this server on loopback (defeats DNS rebinding).
/// - A browser Origin, when present, must be this server (blocks cross-site requests).
/// - POST bodies must be declared JSON, so a cross-site form or "simple" request cannot
///   reach a mutating endpoint without a CORS preflight, which this server never grants.
pub fn check_caller(req: &Request, port: u16) -> std::result::Result<(), String> {
    let allowed = |h: &str| ["127.0.0.1", "localhost", "[::1]"].iter().any(|n| h == format!("{n}:{port}") || h == *n);
    if let Some(h) = &req.host {
        if !allowed(h) {
            return Err(format!("host '{h}' is not this server"));
        }
    }
    if let Some(o) = &req.origin {
        let ok = ["http://127.0.0.1", "http://localhost", "http://[::1]"].iter().any(|b| *o == format!("{b}:{port}"));
        if !ok {
            return Err(format!("requests from origin '{o}' are not accepted"));
        }
    }
    if req.method == "POST" && !req.content_type.as_deref().map_or(false, |c| c.starts_with("application/json")) {
        return Err("POST requests must have Content-Type: application/json".into());
    }
    Ok(())
}

fn respond_raw(stream: &mut TcpStream, status: u16, ctype: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body));
}

fn is_chat_path(path: &str) -> bool {
    matches!(path.trim_end_matches('/'), "/v1/chat/completions" | "/chat/completions")
}

fn respond_sse(stream: &mut TcpStream, body: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body.as_bytes()));
}

fn body_str<'a>(req: &'a Request, key: &str) -> Result<&'a str> {
    req.body.get(key).and_then(Value::as_str).ok_or_else(|| CoreError::new(ErrorCode::BadRequest, format!("body needs a string '{key}'")))
}

/// Route one request. Returns (value, shutdown_requested).
pub fn handle(engine: &Engine, req: &Request) -> (Result<Value>, bool) {
    let segs: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    let m = req.method.as_str();
    let r = match (m, segs.as_slice()) {
        ("GET", ["v1", "health"]) => Ok(json!({"ok": true, "core_version": crate::CORE_VERSION})),
        ("GET", ["v1", "models"]) | ("GET", ["models"]) => Ok(crate::openai::models()),
        ("GET", ["v1", "status"]) => Ok(engine.status()),
        ("GET", ["v1", "config"]) => Ok(engine.config_json()),
        ("GET", ["v1", "hardware"]) => Ok(crate::hw::report()),
        ("GET", ["v1", "capabilities"]) => Ok(engine.capabilities()),
        ("GET", ["v1", "components"]) => Ok(engine.components()),
        ("POST", ["v1", "components", "install"]) => body_str(req, "path").and_then(|p| {
            engine.install(Path::new(p), req.body.get("activate").and_then(Value::as_bool).unwrap_or(false))
        }),
        ("GET", ["v1", "components", id]) => engine.component(id),
        ("POST", ["v1", "components", id, "activate"]) => body_str(req, "version").and_then(|v| engine.activate(id, v)),
        ("POST", ["v1", "components", id, "rollback"]) => engine.rollback(id),
        ("POST", ["v1", "components", id, "enable"]) => engine.set_enabled(id, true),
        ("POST", ["v1", "components", id, "disable"]) => engine.set_enabled(id, false),
        ("POST", ["v1", "components", id, "load"]) => engine.load(id),
        ("POST", ["v1", "components", id, "unload"]) => engine.unload(id),
        ("DELETE", ["v1", "components", id, "versions", v]) => engine.remove(id, v),
        ("POST", ["v1", "diagnose"]) => Ok(engine.diagnose()),
        ("GET", ["v1", "approvals"]) => Ok(engine.approvals()),
        ("POST", ["v1", "approvals", id, "approve"]) => engine.approve(id),
        ("POST", ["v1", "approvals", id, "reject"]) => engine.reject(id),
        ("GET", ["v1", "events"]) => Ok(engine.events(100)),
        ("GET", ["v1", "language-models"]) => engine.models(),
        ("POST", ["v1", "language-models", "use"]) => body_str(req, "model").and_then(|m| engine.models_use(m)),
        ("POST", ["v1", "language-models", "pull"]) => {
            let id = body_str(req, "model").unwrap_or("auto");
            engine.models_pull(id, &mut |m: &str| eprintln!("{m}"))
        }
        ("DELETE", ["v1", "language-models", id]) => engine.models_remove(id),
        ("POST", ["v1", "refresh"]) => engine.refresh().map(|_| engine.components()),
        ("POST", ["v1", "ask"]) => {
            let req_text = req.body.get("request").and_then(Value::as_str)
                .or_else(|| req.body.get("text").and_then(Value::as_str))
                .unwrap_or("");
            let data_text = req.body.get("data").map(|d| match d {
                Value::String(s) => s.clone(),
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            }).unwrap_or_default();

            let combined = match (req_text.trim(), data_text.trim()) {
                ("", "") => return (Err(CoreError::new(ErrorCode::BadRequest, "body needs 'request', 'text', or 'data'")), false),
                ("", d) => d.to_string(),
                (r, "") => r.to_string(),
                (r, d) => format!("{r}\n\n{d}"),
            };
            Ok(engine.ask(&combined))
        }
        ("POST", ["v1", "invoke"]) => body_str(req, "capability").and_then(|c| {
            engine.invoke(c, req.body.get("input").unwrap_or(&Value::Null), req.body.get("component").and_then(Value::as_str))
        }),
        ("POST", ["v1", "memory"]) => body_str(req, "text").and_then(|t| {
            let opt_str = |k: &str| req.body.get(k).and_then(Value::as_str).map(|s| s.to_string());
            let tier = opt_str("tier").unwrap_or_else(|| "shared".into());
            if !matches!(tier.as_str(), "shared" | "domain") {
                return Err(CoreError::new(ErrorCode::InvalidInput, "tier must be 'shared' or 'domain'"));
            }
            let scope = crate::memory::MemoryScope {
                tier,
                edition: engine.cfg.edition.clone(),
                tenant_id: opt_str("tenant_id"),
                user_id: opt_str("user_id"),
                session_id: opt_str("session_id"),
                domain: opt_str("domain"),
                component: opt_str("component"),
            };
            engine.remember_scoped(t, scope)
        }),
        ("GET", ["v1", "memory"]) => {
            let qp = |k: &str| req.query.iter().find(|(qk, _)| qk == k).map(|(_, v)| v.clone());
            let q = qp("q").unwrap_or_default();
            let k = qp("k").and_then(|v| v.parse().ok()).unwrap_or(5);
            let tier = qp("tier").unwrap_or_else(|| "shared".into());
            if tier == "eval" {
                return (Err(CoreError::new(ErrorCode::InvalidInput, "eval tier is not exposed on /v1/memory")), false);
            }
            let filter = crate::memory::MemoryFilter {
                tier: Some(tier),
                edition: Some(engine.cfg.edition.clone()),
                tenant_id: qp("tenant_id"),
                user_id: qp("user_id"),
                session_id: qp("session_id"),
                domain: qp("domain"),
                component: qp("component"),
            };
            engine.recall_scoped(&q, k, &filter)
        }
        ("DELETE", ["v1", "memory", id]) => id
            .parse::<u64>()
            .map_err(|_| CoreError::new(ErrorCode::BadRequest, "invalid memory id"))
            .and_then(|num| Ok(json!({"deleted": engine.delete_memory(num)?, "id": num}))),
        ("POST", ["v1", "memory", "compact"]) => engine.compact_memory(),
        ("GET", ["v1", "eval", "sets"]) => engine.eval_sets(),
        ("GET", ["v1", "eval", "results"]) => engine.eval_results(),
        ("POST", ["v1", "eval", "results"]) => body_str(req, "label").and_then(|label| {
            let report = req.body.get("report").unwrap_or(&req.body);
            engine.save_eval_result(label, report)
        }),
        ("GET", ["v1", "audit"]) => {
            let limit = req.query.iter().find(|(k, _)| k == "limit").and_then(|(_, v)| v.parse().ok()).unwrap_or(200);
            engine.audit_log(limit)
        }
        ("POST", ["v1", "shutdown"]) => return (Ok(json!({"shutting_down": true})), true),
        _ => Err(CoreError::new(ErrorCode::NotFound, format!("no route {m} {}", req.path))),
    };
    (r, false)
}

/// Serve until POST /v1/shutdown. Blocks the calling thread.
pub fn serve(engine: Arc<Engine>, port: u16, ready: impl FnOnce(u16)) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let bound = listener.local_addr()?.port();
    ready(bound);
    let stop = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(mut stream) = conn else { continue };
        if active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            respond(&mut stream, 503, &json!({"error": {"code": "RESOURCE_EXHAUSTED", "message": "too many connections"}}));
            continue;
        }
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let engine = Arc::clone(&engine);
        let stop2 = Arc::clone(&stop);
        let active2 = Arc::clone(&active);
        active.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            let (status, body, quit) = match read_request(&mut stream) {
                Err(e) => (e.code.http_status(), json!({"error": e.to_json()}), false),
                Ok(req) if let Err(why) = check_caller(&req, bound) => (403, json!({"error": {"code": "FORBIDDEN", "message": why}}), false),
                Ok(req) if req.method == "GET" && matches!(req.path.as_str(), "/" | "/index.html") => {
                    respond_raw(&mut stream, 200, "text/html; charset=utf-8", WEB_CONSOLE.as_bytes());
                    active2.fetch_sub(1, Ordering::Relaxed);
                    return;
                }
                Ok(req) if req.method == "GET" && req.path.starts_with("/files/") => {
                    if let Some(canon) = resolve_safe_file(&engine.cfg.data_dir, &req.path) {
                        if let Ok(bytes) = std::fs::read(&canon) {
                            let ctype = if req.path.ends_with(".png") { "image/png" }
                                else if req.path.ends_with(".jpg") || req.path.ends_with(".jpeg") { "image/jpeg" }
                                else if req.path.ends_with(".json") { "application/json" }
                                else { "application/octet-stream" };
                            respond_raw(&mut stream, 200, ctype, &bytes);
                            active2.fetch_sub(1, Ordering::Relaxed);
                            return;
                        }
                    }
                    respond(&mut stream, 404, &json!({"error": {"code": "NOT_FOUND", "message": "file not found"}}));
                    active2.fetch_sub(1, Ordering::Relaxed);
                    return;
                }
                // OpenAI-compatible chat (OpenCode etc.); may answer as server-sent events.
                Ok(req) if req.method == "POST" && is_chat_path(&req.path) => match crate::openai::complete(&engine, &req.body) {
                    Ok(crate::openai::Completion::Json(v)) => (200, v, false),
                    Ok(crate::openai::Completion::Sse(text)) => {
                        respond_sse(&mut stream, &text);
                        active2.fetch_sub(1, Ordering::Relaxed);
                        return;
                    }
                    Err(m) => (400, json!({"error": {"message": m, "type": "invalid_request_error"}}), false),
                },
                Ok(req) => {
                    let (r, quit) = handle(&engine, &req);
                    match r {
                        Ok(v) => (200, v, quit),
                        Err(e) => (e.code.http_status(), json!({"error": e.to_json()}), false),
                    }
                }
            };
            respond(&mut stream, status, &body);
            active2.fetch_sub(1, Ordering::Relaxed);
            if quit {
                stop2.store(true, Ordering::Relaxed);
                // wake the accept loop
                let _ = TcpStream::connect(("127.0.0.1", bound));
            }
        });
    }
    engine.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, host: Option<&str>, origin: Option<&str>, ct: Option<&str>) -> Request {
        Request {
            method: method.into(),
            path: "/v1/ask".into(),
            query: vec![],
            body: Value::Null,
            host: host.map(String::from),
            origin: origin.map(String::from),
            content_type: ct.map(String::from),
        }
    }

    #[test]
    fn caller_checks() {
        let json = Some("application/json");
        // the console, curl and OpenCode
        assert!(check_caller(&req("POST", Some("127.0.0.1:7311"), Some("http://127.0.0.1:7311"), json), 7311).is_ok());
        assert!(check_caller(&req("POST", Some("localhost:7311"), None, Some("application/json; charset=utf-8")), 7311).is_ok());
        assert!(check_caller(&req("GET", Some("127.0.0.1:7311"), None, None), 7311).is_ok());
        // another website in the browser
        assert!(check_caller(&req("POST", Some("127.0.0.1:7311"), Some("https://evil.example"), json), 7311).is_err());
        assert!(check_caller(&req("GET", Some("127.0.0.1:7311"), Some("http://localhost:3000"), None), 7311).is_err());
        // DNS rebinding: a foreign host name pointing at 127.0.0.1
        assert!(check_caller(&req("GET", Some("evil.example:7311"), None, None), 7311).is_err());
        // a cross-site "simple" form post without a JSON content type
        assert!(check_caller(&req("POST", Some("127.0.0.1:7311"), None, Some("text/plain")), 7311).is_err());
        assert!(check_caller(&req("POST", Some("127.0.0.1:7311"), None, None), 7311).is_err());
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(pct_decode("a+b%20c"), "a b c");
        assert_eq!(pct_decode("%D9%81"), "ف");
        assert_eq!(pct_decode("100%"), "100%");
    }

    #[test]
    fn eval_sets_results_and_audit_routes() {
        let tmp = std::env::temp_dir().join(format!("aurioun-api-test-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut cfg = crate::config::Config::default();
        cfg.data_dir = tmp.join("data");
        cfg.source = tmp.join("config").join("aurioun.json");
        std::fs::create_dir_all(&cfg.data_dir).unwrap();
        std::fs::create_dir_all(tmp.join("eval").join("sets")).unwrap();
        std::fs::create_dir_all(tmp.join("eval").join("results")).unwrap();
        std::fs::create_dir_all(tmp.join("training")).unwrap();

        std::fs::write(tmp.join("eval").join("sets").join("dummy.jsonl"), "{\"id\":1}\n{\"id\":2}\n").unwrap();
        std::fs::write(tmp.join("training").join("dummy_test.jsonl"), "{\"text\":\"hi\"}\n").unwrap();
        crate::permissions::audit(&cfg, serde_json::json!({"event": "test_event", "val": 42}));

        let engine = crate::engine::Engine::new(cfg).unwrap();

        // 1. GET /v1/eval/sets
        let (res_sets, _) = handle(&engine, &Request {
            method: "GET".into(),
            path: "/v1/eval/sets".into(),
            query: vec![],
            body: Value::Null,
            host: None,
            origin: None,
            content_type: None,
        });
        assert!(res_sets.is_ok());
        let sets_val = res_sets.unwrap();
        let sets_arr = sets_val["sets"].as_array().unwrap();
        assert!(sets_arr.iter().any(|s| s["name"] == "dummy.jsonl" && s["count"] == 2));
        assert!(sets_arr.iter().any(|s| s["name"] == "dummy_test.jsonl" && s["count"] == 1));

        // 2. POST /v1/eval/results (valid label)
        let (res_save, _) = handle(&engine, &Request {
            method: "POST".into(),
            path: "/v1/eval/results".into(),
            query: vec![],
            body: serde_json::json!({
                "label": "test-label-1",
                "report": {"score": 0.99}
            }),
            host: None,
            origin: None,
            content_type: Some("application/json".into()),
        });
        assert!(res_save.is_ok());

        // 3. POST /v1/eval/results (invalid label)
        let (res_save_bad, _) = handle(&engine, &Request {
            method: "POST".into(),
            path: "/v1/eval/results".into(),
            query: vec![],
            body: serde_json::json!({
                "label": "bad/label!",
                "report": {"score": 0.99}
            }),
            host: None,
            origin: None,
            content_type: Some("application/json".into()),
        });
        assert!(res_save_bad.is_err());

        // 4. GET /v1/eval/results
        let (res_results, _) = handle(&engine, &Request {
            method: "GET".into(),
            path: "/v1/eval/results".into(),
            query: vec![],
            body: Value::Null,
            host: None,
            origin: None,
            content_type: None,
        });
        assert!(res_results.is_ok());
        let results_val = res_results.unwrap();
        assert!(results_val["results"].as_array().unwrap().iter().any(|r| r["label"] == "test-label-1"));

        // 5. GET /v1/audit
        let (res_audit, _) = handle(&engine, &Request {
            method: "GET".into(),
            path: "/v1/audit".into(),
            query: vec![("limit".into(), "10".into())],
            body: Value::Null,
            host: None,
            origin: None,
            content_type: None,
        });
        assert!(res_audit.is_ok());
        let audit_val = res_audit.unwrap();
        assert!(audit_val["entries"].as_array().unwrap().iter().any(|e| e["event"] == "test_event"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn files_path_resolution_blocks_missing_dir_traversal_and_rooted_paths() {
        let base = std::env::temp_dir().join(format!("aco-files-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // When data/files does not exist, resolve_safe_file MUST return None (never empty-prefix bypass)
        let outside = base.join("secret.txt");
        std::fs::write(&outside, "secret").unwrap();
        assert!(resolve_safe_file(&base, "/files/secret.txt").is_none());
        assert!(resolve_safe_file(&base, "/files/../secret.txt").is_none());
        assert!(resolve_safe_file(&base, "/files//Windows/win.ini").is_none());

        // Create data/files and verify traversal, rooted paths, double-encoding, and legitimate files
        let files_dir = base.join("files");
        std::fs::create_dir_all(&files_dir).unwrap();
        let ok_file = files_dir.join("ok.txt");
        std::fs::write(&ok_file, "hello").unwrap();
        assert!(resolve_safe_file(&base, "/files/ok.txt").is_some());
        assert!(resolve_safe_file(&base, "/files/../secret.txt").is_none());
        assert!(resolve_safe_file(&base, "/files//secret.txt").is_none());
        assert!(resolve_safe_file(&base, "/files/%2e%2e/secret.txt").is_none());
        assert!(resolve_safe_file(&base, "/files/C:secret.txt").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn config_masks_db_credentials_and_eval_rejects_dots() {
        let tmp = std::env::temp_dir().join(format!("aco-cfg-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.experts_dir = tmp.join("experts");
        cfg.data_dir = tmp.join("data");
        cfg.source = tmp.join("config").join("aurioun.json");
        cfg.permissions.db.connections.insert("main".into(), "postgres://admin:topsecret@db.internal:5432/prod".into());
        let engine = Engine::new(cfg).unwrap();

        let (res_cfg, _) = handle(&engine, &req("GET", Some("127.0.0.1"), None, None).with_path("/v1/config"));
        let masked = res_cfg.unwrap();
        assert_eq!(masked["permissions"]["db"]["connections"]["main"], "postgres://***@db.internal:5432/prod");

        for bad in [".", "..", ".hidden", "run..1"] {
            let mut r = req("POST", Some("127.0.0.1"), None, Some("application/json"));
            r.path = "/v1/eval/results".into();
            r.body = json!({"label": bad, "report": {}});
            assert!(handle(&engine, &r).0.is_err(), "expected dot rejection for {bad}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
impl Request {
    fn with_path(mut self, p: &str) -> Self {
        self.path = p.into();
        self
    }
}
