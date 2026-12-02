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
//! | POST   | /v1/ask                                | {"request", "files"?}         |
//! | POST   | /v1/invoke                             | {"capability", "input", "component"?} |
//! | POST   | /v1/memory                             | {"text": s}                   |
//! | GET    | /v1/memory?q=...&k=5                   |                               |
//! | GET    | /v1/eval/sets                          |                               |
//! | GET    | /v1/eval/results                       |                               |
//! | POST   | /v1/eval/results                       | {"label": s, "report": {...}} |
//! | GET    | /v1/audit?limit=200                    |                               |
//! | GET    | /v1/feedback/queue                     |                               |
//! | POST   | /v1/feedback/{id}/verify               | {"reason": s, "actor": s}     |
//! | POST   | /v1/feedback/{id}/reject               | {"reason": s, "actor": s}     |
//! | POST   | /v1/feedback/promote                   | {"since": s, "actor": s}      |
//! | POST   | /v1/shutdown                           |                               |
//!
//! Loopback only (`127.0.0.1`). When `api_token` (or `AURIOUN_API_TOKEN`) is set,
//! bearer authentication is enforced on `/v1/*` (except `/v1/health`) and `/files/*`.

use crate::engine::{AttachmentInput, Engine};
use crate::error::{CoreError, ErrorCode, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

// Several attachments can arrive in one JSON body (base64 is ~4/3 of the bytes).
const MAX_BODY: usize = 32 * 1024 * 1024;
const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: usize = 24 * 1024 * 1024;
const MAX_REQUEST_LINE: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 32;

/// Standard base64 (with padding). Small enough to keep the Core dependency-free.
fn decode_base64(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err(CoreError::new(ErrorCode::BadRequest, "file data is not valid base64")),
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Value,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub content_type: Option<String>,
    pub authorization: Option<String>,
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

fn read_request(stream: &mut TcpStream, cfg: &crate::config::Config) -> Result<Request> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let line = read_bounded_line(&mut reader, MAX_REQUEST_LINE, "request line")?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_uppercase();
    let target = parts.next().unwrap_or("/").to_string();
    let mut len = 0usize;
    let mut header_count = 0usize;
    let mut header_bytes = 0usize;
    let (mut host, mut origin, mut content_type, mut authorization) = (None, None, None, None);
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
            } else if k.eq_ignore_ascii_case("authorization") {
                if authorization.is_some() {
                    return Err(CoreError::new(ErrorCode::BadRequest, "duplicate Authorization header"));
                }
                authorization = Some(v.trim().to_string());
            }
        }
    }
    if len > MAX_BODY {
        return Err(CoreError::new(ErrorCode::BadRequest, "body too large"));
    }
    // A read request carries nothing: refusing a body keeps a public route (`GET /v1/health`)
    // from making the server buffer 32 MiB per connection before any check runs.
    if matches!(method.as_str(), "GET" | "HEAD") && len > 0 {
        return Err(CoreError::new(ErrorCode::BadRequest, "GET must not carry a body"));
    }
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    let query: Vec<(String, String)> = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect();
    // Authenticate on the request head, before a single byte of the body is read: otherwise an
    // unauthenticated caller could make the server buffer MAX_BODY and parse it first, and hold
    // the connection open by trickling the body.
    let head = Request {
        method: method.clone(),
        path: pct_decode(path),
        query: query.clone(),
        body: Value::Null,
        host: host.clone(),
        origin: origin.clone(),
        content_type: content_type.clone(),
        authorization: authorization.clone(),
    };
    check_auth(cfg, &head).map_err(|why| CoreError::new(ErrorCode::Unauthorized, why))?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let body = if buf.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice(&buf).map_err(|e| CoreError::new(ErrorCode::BadRequest, format!("body is not JSON: {e}")))?
    };
    Ok(Request { method, path: pct_decode(path), query, body, host, origin, content_type, authorization })
}

fn respond(stream: &mut TcpStream, status: u16, body: &Value) {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let extra = if status == 401 { "WWW-Authenticate: Bearer\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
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

/// Routes accessible without a bearer token even when `api_token` is configured.
pub fn is_public_route(method: &str, path: &str) -> bool {
    method == "GET" && matches!(path, "/" | "/index.html" | "/favicon.ico" | "/v1/health" | "/v1/health/")
}

fn const_time_token_eq(expected: &str, candidate: &str) -> bool {
    let eh = crate::sha256::hex(expected.as_bytes());
    let ch = crate::sha256::hex(candidate.as_bytes());
    let mut diff = 0u8;
    for (&a, &b) in eh.as_bytes().iter().zip(ch.as_bytes()) {
        diff |= std::hint::black_box(a ^ b);
    }
    diff == 0
}

fn extract_bearer(header: Option<&str>) -> Option<&str> {
    let h = header?.trim();
    if !h.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")) {
        return None;
    }
    let tok = h.get(7..)?.trim();
    (!tok.is_empty()).then_some(tok)
}

/// Enforce optional bearer authentication (`Config::api_token` / `AURIOUN_API_TOKEN`).
/// Returns `Ok(())` when no token is configured so unauthenticated loopback callers keep working.
pub fn check_auth(cfg: &crate::config::Config, req: &Request) -> std::result::Result<(), String> {
    let Some(expected) = cfg.effective_api_token() else {
        return Ok(());
    };
    if is_public_route(&req.method, &req.path) {
        return Ok(());
    }
    let Some(given) = extract_bearer(req.authorization.as_deref()) else {
        return Err("a valid bearer token is required".into());
    };
    if !const_time_token_eq(expected, given) {
        return Err("invalid bearer token".into());
    }
    Ok(())
}

/// Operator actions are only meaningful when an API token protects them. Refuse clearly
/// (and name the remedy) when none is configured, so a loopback caller cannot silently
/// act as the operator.
fn require_operator_token(cfg: &crate::config::Config, req: &Request) -> std::result::Result<(), String> {
    let Some(expected) = cfg.effective_api_token() else {
        return Err("operator actions require an API token, but none is configured; set api_token in config/aurioun.json (or AURIOUN_API_TOKEN), then send 'Authorization: Bearer <token>'".into());
    };
    let Some(given) = extract_bearer(req.authorization.as_deref()) else {
        return Err("operator actions require 'Authorization: Bearer <api_token>' (set api_token in config/aurioun.json or AURIOUN_API_TOKEN if none is configured)".into());
    };
    if !const_time_token_eq(expected, given) {
        return Err("operator action refused: the bearer token does not match the configured api_token".into());
    }
    Ok(())
}

/// Read the mandatory `actor` and, when the action is the operator's (or the route is
/// operator-only, like promotion), require the configured bearer token.
fn feedback_actor(cfg: &crate::config::Config, req: &Request, operator_only: bool) -> Result<String> {
    let actor = req.body.get("actor").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if actor.is_empty() {
        return Err(CoreError::new(
            ErrorCode::BadRequest,
            "body needs a non-empty string 'actor' (operator verification/rejection/promotion must name who is acting)",
        ));
    }
    if operator_only || crate::feedback::is_operator(actor) {
        require_operator_token(cfg, req).map_err(|why| CoreError::new(ErrorCode::Unauthorized, why))?;
    }
    Ok(actor.to_string())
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
    if let Err(why) = check_auth(&engine.cfg, req) {
        return (Err(CoreError::new(ErrorCode::Unauthorized, why)), false);
    }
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
            let conversation = req.body.get("conversation").and_then(Value::as_str);
            // Several files: `files: [{name, base64|text}]` (the console reads binary files
            // as base64; text files may be sent as `text`). The legacy `data`/`file_name`
            // pair below stays for one text file.
            let mut files: Vec<AttachmentInput> = Vec::new();
            if let Some(arr) = req.body.get("files").and_then(Value::as_array) {
                if arr.len() > MAX_FILES {
                    return (Err(CoreError::new(ErrorCode::BadRequest, format!("at most {MAX_FILES} files per request"))), false);
                }
                for f in arr {
                    let name = f.get("name").and_then(Value::as_str).unwrap_or("attachment");
                    let bytes = if let Some(t) = f.get("text").and_then(Value::as_str) {
                        t.as_bytes().to_vec()
                    } else if let Some(b) = f.get("base64").and_then(Value::as_str) {
                        match decode_base64(b) {
                            Ok(v) => v,
                            Err(e) => return (Err(e), false),
                        }
                    } else if let Some(d) = f.get("data").and_then(Value::as_str) {
                        d.as_bytes().to_vec()
                    } else {
                        continue;
                    };
                    if bytes.len() > MAX_FILE_BYTES {
                        return (Err(CoreError::new(ErrorCode::BadRequest, format!("file '{name}' is larger than 24 MB"))), false);
                    }
                    files.push(AttachmentInput { name: name.to_string(), bytes });
                }
            }
            if !files.is_empty() {
                return (Ok(engine.ask_with_attachments(req_text, &files, conversation)), false);
            }
            if req_text.trim().is_empty() && data_text.trim().is_empty() {
                return (Err(CoreError::new(ErrorCode::BadRequest, "body needs 'request', 'text', 'data' or 'files'")), false);
            }
            // The attachment is answered over but never decides the route (see `ask_full`).
            // The console sends the attached file's name so it is saved under it.
            let file_name = req.body.get("file_name").and_then(Value::as_str)
                .or_else(|| req.body.get("file").and_then(|f| f.get("name")).and_then(Value::as_str));
            Ok(engine.ask_full(req_text, &data_text, conversation, file_name))
        }
        ("GET", ["v1", "conversations"]) => Ok(engine.conversations()),
        ("GET", ["v1", "conversations", id]) => engine.conversation(id),
        ("DELETE", ["v1", "conversations", id]) => engine.clear_conversation(id),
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
        ("GET", ["v1", "feedback", "queue"]) => engine.feedback_queue(),
        ("POST", ["v1", "feedback", id, "verify"]) => body_str(req, "reason").and_then(|reason| {
            let actor = feedback_actor(&engine.cfg, req, false)?;
            engine.feedback_verify(id, reason, &actor)
        }),
        ("POST", ["v1", "feedback", id, "reject"]) => body_str(req, "reason").and_then(|reason| {
            let actor = feedback_actor(&engine.cfg, req, false)?;
            engine.feedback_reject(id, reason, &actor)
        }),
        ("POST", ["v1", "feedback", "promote"]) => feedback_actor(&engine.cfg, req, true).and_then(|actor| {
            let since = req.body.get("since").and_then(Value::as_str).unwrap_or("all");
            engine.feedback_promote(since, &actor)
        }),
        ("POST", ["v1", "shutdown"]) => return (Ok(json!({"shutting_down": true})), true),
        _ => Err(CoreError::new(ErrorCode::NotFound, format!("no route {m} {}", req.path))),
    };
    (r, false)
}

/// Serve until POST /v1/shutdown. Blocks the calling thread.
pub fn serve(engine: Arc<Engine>, port: u16, ready: impl FnOnce(u16)) -> Result<()> {
    match engine.cfg.effective_api_token() {
        Some(_) => eprintln!("api auth: bearer token required on /v1/* and /files/*; / , /index.html , /favicon.ico and /v1/health stay public"),
        None => eprintln!("api auth: off (loopback only)"),
    }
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
            struct ActiveGuard(Arc<AtomicUsize>);
            impl Drop for ActiveGuard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Relaxed);
                }
            }
            let _guard = ActiveGuard(active2);
            let (status, body, quit) = match read_request(&mut stream, &engine.cfg) {
                Err(e) => (e.code.http_status(), json!({"error": e.to_json()}), false),
                Ok(req) if let Err(why) = check_caller(&req, bound) => (403, json!({"error": {"code": "FORBIDDEN", "message": why}}), false),
                Ok(req) if let Err(why) = check_auth(&engine.cfg, &req) => (401, json!({"error": {"code": "UNAUTHORIZED", "message": why}}), false),
                Ok(req) if req.method == "GET" && matches!(req.path.as_str(), "/" | "/index.html") => {
                    respond_raw(&mut stream, 200, "text/html; charset=utf-8", WEB_CONSOLE.as_bytes());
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
                            return;
                        }
                    }
                    respond(&mut stream, 404, &json!({"error": {"code": "NOT_FOUND", "message": "file not found"}}));
                    return;
                }
                // OpenAI-compatible chat (OpenCode etc.); may answer as server-sent events.
                Ok(req) if req.method == "POST" && is_chat_path(&req.path) => match crate::openai::complete(&engine, &req.body) {
                    Ok(crate::openai::Completion::Json(v)) => (200, v, false),
                    Ok(crate::openai::Completion::Sse(text)) => {
                        respond_sse(&mut stream, &text);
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
            authorization: None,
        }
    }

    #[test]
    fn base64_decodes_attachments() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVs\nbG8=").unwrap(), b"hello");
        assert!(decode_base64("").unwrap().is_empty());
        assert!(decode_base64("!!!").is_err());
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
            authorization: None,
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
            authorization: None,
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
            authorization: None,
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
            authorization: None,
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
            authorization: None,
        });
        assert!(res_audit.is_ok());
        let audit_val = res_audit.unwrap();
        assert!(audit_val["entries"].as_array().unwrap().iter().any(|e| e["event"] == "test_event"));

        // 6. GET /v1/feedback/queue + POST /v1/feedback/{id}/verify
        let exp = tmp.join("data").join("experts").join("real-estate");
        std::fs::create_dir_all(&exp).unwrap();
        let fb_id = crate::feedback::correction_id("فيلا 250م", "property_type", &json!("فيلا"));
        std::fs::write(
            exp.join("feedback.jsonl"),
            format!("{}\n", json!({"id": fb_id, "at": 1700000000u64, "source": "crm-ui", "text": "فيلا 250م", "corrections": [{"field": "property_type", "chosen": "فيلا", "old_value": null}]})),
        ).unwrap();
        let (res_q, _) = handle(&engine, &Request {
            method: "GET".into(),
            path: "/v1/feedback/queue".into(),
            query: vec![],
            body: Value::Null,
            host: None, origin: None, content_type: None, authorization: None,
        });
        let q_val = res_q.unwrap();
        assert_eq!(q_val["pending"], 1);
        assert_eq!(q_val["items"][0]["id"], fb_id);

        // No token is configured here, so a non-operator needs two independent confirmations.
        let (res_v1, _) = handle(&engine, &Request {
            method: "POST".into(),
            path: format!("/v1/feedback/{fb_id}/verify"),
            query: vec![],
            body: json!({"reason": "confirmed via api", "actor": "llm-local"}),
            host: None, origin: None, content_type: None, authorization: None,
        });
        assert_eq!(res_v1.unwrap()["state"], "pending");
        let (res_v, _) = handle(&engine, &Request {
            method: "POST".into(),
            path: format!("/v1/feedback/{fb_id}/verify"),
            query: vec![],
            body: json!({"reason": "confirmed by rules", "actor": "real-estate"}),
            host: None, origin: None, content_type: None, authorization: None,
        });
        assert_eq!(res_v.unwrap()["state"], "verified");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn post_feedback(path: &str, body: Value, auth: Option<&str>) -> Request {
        Request {
            method: "POST".into(),
            path: path.into(),
            query: vec![],
            body,
            host: None,
            origin: None,
            content_type: Some("application/json".into()),
            authorization: auth.map(String::from),
        }
    }

    #[test]
    fn feedback_actions_require_an_actor_and_an_operator_token() {
        let tmp = std::env::temp_dir().join(format!(
            "aco-fb-auth-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let mut cfg = crate::config::Config::default();
        cfg.experts_dir = tmp.join("experts");
        cfg.data_dir = tmp.join("data");
        cfg.source = tmp.join("config").join("aurioun.json");
        let exp = cfg.data_dir.join("experts").join("real-estate");
        std::fs::create_dir_all(&exp).unwrap();

        let text = "فيلا 250م";
        let id = crate::feedback::correction_id(text, "property_type", &json!("فيلا"));
        let rec = json!({
            "id": id, "at": 1700000000u64, "source": "crm-ui", "text": text,
            "corrections": [{"field": "property_type", "chosen": "فيلا", "old_value": null}]
        });
        std::fs::write(exp.join("feedback.jsonl"), format!("{rec}\n")).unwrap();

        // No token configured: an omitted actor is a bad request on every route.
        let engine = Engine::new(cfg.clone()).unwrap();
        let verify_path = format!("/v1/feedback/{id}/verify");
        let reject_path = format!("/v1/feedback/{id}/reject");
        for (path, body) in [
            (verify_path.as_str(), json!({"reason": "x"})),
            (reject_path.as_str(), json!({"reason": "x"})),
            ("/v1/feedback/promote", json!({"since": "all"})),
        ] {
            let (res, _) = handle(&engine, &post_feedback(path, body, None));
            assert_eq!(res.unwrap_err().code, ErrorCode::BadRequest, "actor must be mandatory on {path}");
        }

        // No token configured: an operator action is refused and names the remedy.
        for (path, body) in [
            (verify_path.as_str(), json!({"reason": "x", "actor": "OPERATOR"})),
            (reject_path.as_str(), json!({"reason": "x", "actor": "Operator"})),
            ("/v1/feedback/promote", json!({"since": "all", "actor": "operator"})),
        ] {
            let err = handle(&engine, &post_feedback(path, body, None)).0.unwrap_err();
            assert_eq!(err.code, ErrorCode::Unauthorized, "operator must be refused without a token on {path}");
            assert!(err.message.contains("api_token"), "remedy must name api_token: {}", err.message);
        }

        // Token configured: operator without the bearer is still refused.
        let mut secured = cfg.clone();
        secured.api_token = Some("feedback-token-123456".into());
        let secured_engine = Engine::new(secured).unwrap();

        let err = handle(&secured_engine, &post_feedback(&verify_path, json!({"reason": "x", "actor": "operator"}), None)).0.unwrap_err();
        assert_eq!(err.code, ErrorCode::Unauthorized);
        let err = handle(&secured_engine, &post_feedback(&verify_path, json!({"reason": "x", "actor": "operator"}), Some("Bearer wrong-token"))).0.unwrap_err();
        assert_eq!(err.code, ErrorCode::Unauthorized);

        // Correct bearer: the operator action succeeds, and the audit names the actor.
        let (ok, _) = handle(&secured_engine, &post_feedback(&verify_path, json!({"reason": "ok", "actor": "operator"}), Some("Bearer feedback-token-123456")));
        assert_eq!(ok.unwrap()["state"], "verified");
        let (rej, _) = handle(&secured_engine, &post_feedback(&reject_path, json!({"reason": "no", "actor": "operator"}), Some("Bearer feedback-token-123456")));
        assert_eq!(rej.unwrap()["state"], "rejected");
        let audit = std::fs::read_to_string(cfg.data_dir.join("audit.jsonl")).unwrap();
        assert!(audit.contains("\"actor\":\"operator\""), "{audit}");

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

    /// Sends only the request head, with a large Content-Length and no body, and returns the
    /// status. The server must answer 401 without waiting for the body: authentication happens
    /// before any body byte is read.
    fn http_head_only(port: u16, method: &str, path: &str, content_length: usize) -> u16 {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let raw = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {content_length}\r\n\r\n");
        s.write_all(raw.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0)
    }

    fn http_call(port: u16, method: &str, path: &str, auth: Option<&str>, body: Option<&str>) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut raw_req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
        if let Some(a) = auth {
            raw_req.push_str(&format!("Authorization: {a}\r\n"));
        }
        if let Some(b) = body {
            raw_req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
        } else if method == "POST" {
            raw_req.push_str("Content-Type: application/json\r\nContent-Length: 0\r\n");
        }
        raw_req.push_str("\r\n");
        if let Some(b) = body {
            raw_req.push_str(b);
        }
        s.write_all(raw_req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        let (head, resp_body) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_string(), resp_body.to_string())
    }

    #[test]
    fn bearer_auth_checks_and_config_masking() {
        let tmp = std::env::temp_dir().join(format!("aco-auth-unit-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut cfg = crate::config::Config::default();
        cfg.experts_dir = tmp.join("experts");
        cfg.data_dir = tmp.join("data");
        cfg.source = tmp.join("config").join("aurioun.json");
        std::fs::create_dir_all(&cfg.data_dir).unwrap();

        // 1. Backward-compatible None (and whitespace-only token): loopback succeeds and api_token is omitted
        let open_engine = Engine::new(cfg.clone()).unwrap();
        assert!(check_auth(&open_engine.cfg, &req("GET", None, None, None).with_path("/v1/status")).is_ok());
        let (open_cfg, _) = handle(&open_engine, &req("GET", None, None, None).with_path("/v1/config"));
        let open_cfg = open_cfg.unwrap();
        assert!(open_cfg.get("api_token").is_none());

        let mut ws_cfg = cfg.clone();
        ws_cfg.api_token = Some("   ".into());
        let ws_engine = Engine::new(ws_cfg).unwrap();
        assert!(check_auth(&ws_engine.cfg, &req("GET", None, None, None).with_path("/v1/status")).is_ok());
        let (ws_res, _) = handle(&ws_engine, &req("GET", None, None, None).with_path("/v1/config"));
        assert!(ws_res.unwrap().get("api_token").is_none());

        // 2. Configured api_token: reject missing/wrong, accept valid, keep health public, mask config
        cfg.api_token = Some("top-secret-token-123".into());
        let engine = Engine::new(cfg).unwrap();

        assert!(check_auth(&engine.cfg, &req("GET", None, None, None).with_path("/")).is_ok());
        assert!(check_auth(&engine.cfg, &req("GET", None, None, None).with_path("/favicon.ico")).is_ok());
        assert!(check_auth(&engine.cfg, &req("GET", None, None, None).with_path("/v1/health")).is_ok());
        assert!(check_auth(&engine.cfg, &req("GET", None, None, None).with_path("/v1/status")).is_err());
        assert!(check_auth(&engine.cfg, &req("GET", None, None, None).with_path("/files/a.txt")).is_err());

        // Missing token on /v1/config -> Unauthorized (401)
        let (no_tok, _) = handle(&engine, &req("GET", None, None, None).with_path("/v1/config"));
        assert_eq!(no_tok.unwrap_err().code, ErrorCode::Unauthorized);

        // Wrong token and multi-byte UTF-8 Authorization on /v1/config -> Unauthorized (401), never panic
        assert_eq!(extract_bearer(Some("Bear😀xx")), None);
        let (utf8_tok, _) = handle(
            &engine,
            &req("GET", None, None, None)
                .with_path("/v1/config")
                .with_auth("Bear😀xx"),
        );
        assert_eq!(utf8_tok.unwrap_err().code, ErrorCode::Unauthorized);
        let (bad_tok, _) = handle(
            &engine,
            &req("GET", None, None, None)
                .with_path("/v1/config")
                .with_auth("Bearer wrong-token"),
        );
        assert_eq!(bad_tok.unwrap_err().code, ErrorCode::Unauthorized);

        // Public /v1/health succeeds without token
        let (health_res, _) = handle(&engine, &req("GET", None, None, None).with_path("/v1/health"));
        assert_eq!(health_res.unwrap()["ok"], true);

        // Valid bearer token on /v1/config succeeds and masks api_token
        let (ok_cfg, _) = handle(
            &engine,
            &req("GET", None, None, None)
                .with_path("/v1/config")
                .with_auth("Bearer top-secret-token-123"),
        );
        let cfg_json = ok_cfg.unwrap();
        assert_eq!(cfg_json["api_token"], "***");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn serve_loopback_enforces_bearer_token_when_set_and_allows_unset() {
        // Part A: With api_token configured
        let tmp = std::env::temp_dir().join(format!("aco-auth-srv-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut cfg = crate::config::Config::default();
        cfg.experts_dir = tmp.join("experts");
        cfg.data_dir = tmp.join("data");
        cfg.source = tmp.join("config").join("aurioun.json");
        cfg.api_token = Some("loopback-secret-42".into());
        std::fs::create_dir_all(cfg.data_dir.join("files")).unwrap();
        std::fs::write(cfg.data_dir.join("files").join("hello.txt"), "hi").unwrap();

        let engine = Arc::new(Engine::new(cfg).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        let srv = std::thread::spawn(move || serve(engine, 0, move |p| { let _ = tx.send(p); }));
        let port = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Public routes remain accessible without Authorization
        let (st_root, _, body_root) = http_call(port, "GET", "/", None, None);
        assert_eq!(st_root, 200);
        assert!(body_root.contains("Aurioun Core One"));

        let (st_health, _, body_health) = http_call(port, "GET", "/v1/health", None, None);
        assert_eq!(st_health, 200);
        assert!(body_health.contains("\"ok\":true"));

        let (st_fav, _, _) = http_call(port, "GET", "/favicon.ico", None, None);
        assert_eq!(st_fav, 404);

        // Protected API and /files/* routes reject missing/wrong bearer token with 401 + WWW-Authenticate
        let (st_unauth, head_unauth, _) = http_call(port, "GET", "/v1/status", None, None);
        assert_eq!(st_unauth, 401);
        assert!(head_unauth.to_ascii_lowercase().contains("www-authenticate: bearer"), "{head_unauth}");

        let (st_bad, _, _) = http_call(port, "GET", "/v1/config", Some("Bearer nope"), None);
        assert_eq!(st_bad, 401);

        let (st_utf8_bad, _, _) = http_call(port, "GET", "/v1/config", Some("Bear😀xx"), None);
        assert_eq!(st_utf8_bad, 401);

        let (st_file_unauth, _, _) = http_call(port, "GET", "/files/hello.txt", None, None);
        assert_eq!(st_file_unauth, 401);

        // Valid bearer succeeds for /files/* and /v1/* (and /v1/config masks api_token)
        let (st_file_ok, _, body_file_ok) = http_call(port, "GET", "/files/hello.txt", Some("Bearer loopback-secret-42"), None);
        assert_eq!(st_file_ok, 200);
        assert_eq!(body_file_ok, "hi");

        let (st_cfg_ok, _, body_cfg_ok) = http_call(port, "GET", "/v1/config", Some("Bearer loopback-secret-42"), None);
        assert_eq!(st_cfg_ok, 200);
        let cfg_v: Value = serde_json::from_str(&body_cfg_ok).unwrap();
        assert_eq!(cfg_v["api_token"], "***");

        // Shutdown requires bearer token too
        let (st_shut_bad, _, _) = http_call(port, "POST", "/v1/shutdown", None, Some("{}"));
        assert_eq!(st_shut_bad, 401);

        // The head alone is enough to get 401: the 4 MiB body is never read.
        assert_eq!(http_head_only(port, "POST", "/v1/ask", 4 * 1024 * 1024), 401);

        // A public read route cannot be used to make the server buffer a 32 MiB body either.
        assert_eq!(http_head_only(port, "GET", "/v1/health", 32 * 1024 * 1024), 400);
        let (st_shut_ok, _, _) = http_call(port, "POST", "/v1/shutdown", Some("Bearer loopback-secret-42"), Some("{}"));
        assert_eq!(st_shut_ok, 200);
        srv.join().unwrap().unwrap();

        // Part B: With api_token = None (backward-compatible loopback)
        let mut cfg_open = crate::config::Config::default();
        cfg_open.experts_dir = tmp.join("experts");
        cfg_open.data_dir = tmp.join("data");
        cfg_open.source = tmp.join("config").join("aurioun.json");
        let engine_open = Arc::new(Engine::new(cfg_open).unwrap());
        let (tx2, rx2) = std::sync::mpsc::channel();
        let srv2 = std::thread::spawn(move || serve(engine_open, 0, move |p| { let _ = tx2.send(p); }));
        let port2 = rx2.recv_timeout(Duration::from_secs(5)).unwrap();

        let (st_open_status, _, _) = http_call(port2, "GET", "/v1/status", None, None);
        assert_eq!(st_open_status, 200);
        let (st_open_shut, _, _) = http_call(port2, "POST", "/v1/shutdown", None, Some("{}"));
        assert_eq!(st_open_shut, 200);
        srv2.join().unwrap().unwrap();

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
impl Request {
    fn with_path(mut self, p: &str) -> Self {
        self.path = p.into();
        self
    }

    fn with_auth(mut self, a: &str) -> Self {
        self.authorization = Some(a.into());
        self
    }
}
