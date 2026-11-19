//! Component side of ACP v1 (see spec/PROTOCOL.md): one place for the request loop, calls
//! back into the Core, events, and the permission grant, so every tool and Expert behaves
//! the same and none of them reimplements it.
//!
//! ```ignore
//! struct Echo;
//! impl acp::Component for Echo {
//!     fn id(&self) -> &str { "echo" }
//!     fn capabilities(&self) -> Vec<&'static str> { vec!["echo.say"] }
//!     fn invoke(&mut self, cap: &str, input: &Value, core: &mut acp::Core) -> acp::Result { Ok(input.clone()) }
//! }
//! fn main() { acp::serve(Echo) }
//! ```

pub mod http;
pub mod text;

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub type Result<T = Value> = std::result::Result<T, Error>;

#[derive(Debug, Clone)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

pub fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T> {
    Err(Error { code, message: message.into() })
}
pub fn invalid<T>(message: impl Into<String>) -> Result<T> {
    fail("INVALID_INPUT", message)
}

/// Write side shared with background threads (events).
#[derive(Clone)]
pub struct Out(Arc<Mutex<std::io::Stdout>>);

impl Out {
    fn line(&self, v: &Value) {
        let mut o = self.0.lock().unwrap();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }
    /// Emit an event to the Core's event bus (any time, any thread).
    pub fn event(&self, kind: &str, data: Value) {
        self.line(&json!({"event": {"type": kind, "data": data}}));
    }
}

/// The Core, as seen while serving a request: call its capabilities, emit events.
pub struct Core<'a> {
    input: &'a mut dyn Iterator<Item = String>,
    pub out: Out,
    next_call: u64,
}

impl Core<'_> {
    /// Run another component's capability through the Core (schemas, permissions and
    /// approvals apply). Blocks until the Core answers.
    pub fn call(&mut self, capability: &str, input: Value) -> Result {
        self.next_call += 1;
        let n = self.next_call;
        self.out.line(&json!({"call": n, "capability": capability, "input": input}));
        while let Some(line) = self.input.next() {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v.get("call").and_then(Value::as_u64) != Some(n) {
                continue;
            }
            return if v["ok"] == true {
                Ok(v["result"].clone())
            } else {
                Err(Error { code: "INTERNAL", message: format!("{}: {}", v["error"]["code"].as_str().unwrap_or("ERROR"), v["error"]["message"].as_str().unwrap_or("")) })
            };
        }
        fail("INTERNAL", "the Core closed the connection during a call")
    }
}

pub trait Component {
    fn id(&self) -> &str;
    fn capabilities(&self) -> Vec<&'static str>;
    fn invoke(&mut self, capability: &str, input: &Value, core: &mut Core) -> Result;
    /// Load models or start background work. Called on `load` and before the first invoke.
    fn load(&mut self, _out: &Out) -> Result<()> {
        Ok(())
    }
    fn unload(&mut self) {}
}

fn version(default: &str) -> String {
    std::fs::read_to_string("component.json")
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|m| m.get("version").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| default.to_string())
}

/// Serve requests on stdin/stdout until `shutdown` or end of input.
pub fn serve<C: Component>(mut c: C) {
    let out = Out(Arc::new(Mutex::new(std::io::stdout())));
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines().map_while(|l| l.ok());
    let mut loaded = false;
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                out.line(&json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": format!("not JSON: {e}"), "retryable": false}}));
                continue;
            }
        };
        if req.get("call").is_some() {
            continue; // a late answer to a call that timed out
        }
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let op = req.get("op").and_then(Value::as_str).unwrap_or("");
        let res: Result = match op {
            "hello" => Ok(json!({"component": c.id(), "version": version(env!("CARGO_PKG_VERSION")), "protocol": 1, "capabilities": c.capabilities()})),
            "health" => Ok(json!({"status": if loaded { "ready" } else { "idle" }, "loaded": loaded, "rss_mb": null})),
            "load" => c.load(&out).map(|_| {
                loaded = true;
                json!({"loaded": true, "load_ms": 0})
            }),
            "unload" => {
                c.unload();
                loaded = false;
                Ok(json!({"loaded": false}))
            }
            "invoke" => {
                let r = if loaded { Ok(()) } else { c.load(&out) };
                loaded = r.is_ok();
                r.and_then(|_| {
                    let cap = req.get("capability").and_then(Value::as_str).unwrap_or("");
                    if !c.capabilities().contains(&cap) {
                        return fail("UNKNOWN_CAPABILITY", format!("unknown capability '{cap}'"));
                    }
                    let mut core = Core { input: &mut lines, out: out.clone(), next_call: 0 };
                    c.invoke(cap, req.get("input").unwrap_or(&Value::Null), &mut core)
                })
            }
            "shutdown" => {
                c.unload();
                out.line(&json!({"id": id, "ok": true, "result": {}}));
                return;
            }
            other => fail("BAD_REQUEST", format!("unknown op '{other}'")),
        };
        out.line(&match res {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err(e) => json!({"id": id, "ok": false, "error": {"code": e.code, "message": e.message, "retryable": e.code == "INTERNAL"}}),
        });
    }
}

// ---- permission grant ------------------------------------------------------------------------

/// What the Core granted this component (`AURIOUN_PERMISSIONS`). Tools check every
/// action against it, even though the Core checked the manifest already.
#[derive(Debug, Clone, Default)]
pub struct Grant {
    pub raw: Value,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

fn canon_roots(v: &Value) -> Vec<PathBuf> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|p| {
            let p = PathBuf::from(p);
            let _ = std::fs::create_dir_all(&p);
            p.canonicalize().ok().map(|c| clean(&c))
        })
        .collect()
}

impl Grant {
    pub fn from_env() -> Grant {
        let raw: Value = std::env::var("AURIOUN_PERMISSIONS").ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        Grant { read: canon_roots(&raw["fs_read"]), write: canon_roots(&raw["fs_write"]), raw }
    }
    pub fn approval_required(&self) -> bool {
        self.raw["approval"].as_str() != Some("none")
    }
    pub fn data_dir(&self) -> Option<PathBuf> {
        self.raw["data"].as_str().map(PathBuf::from)
    }
    pub fn backups_dir(&self) -> Option<PathBuf> {
        self.raw["backups"].as_str().map(PathBuf::from)
    }
    pub fn net(&self) -> bool {
        !self.raw["net"].is_null()
    }
    pub fn net_host_allowed(&self, host: &str) -> bool {
        let hosts: Vec<&str> = self.raw["net"]["hosts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        self.net() && (hosts.is_empty() || hosts.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))))
    }

    /// Resolve `p` (relative = first readable root) and require it inside `roots`.
    fn inside(p: &str, roots: &[PathBuf], what: &str, must_exist: bool) -> Result<PathBuf> {
        if roots.is_empty() {
            return fail("NOT_READY", format!("no folder granted for {what}"));
        }
        let raw = PathBuf::from(p);
        let full = if raw.is_absolute() { raw } else { roots[0].join(raw) };
        // An existing path is canonicalised; a new one through its nearest existing
        // ancestor, and the part that does not exist yet may not contain "..".
        let canon = if full.exists() {
            full.canonicalize().map_err(|e| Error { code: "INVALID_INPUT", message: format!("{}: {e}", full.display()) })?
        } else if must_exist {
            return invalid(format!("{} does not exist", full.display()));
        } else {
            let mut base = full.as_path();
            let mut rest = Vec::new();
            while !base.exists() {
                rest.push(base.file_name().ok_or(Error { code: "INVALID_INPUT", message: "bad path".into() })?.to_owned());
                base = base.parent().ok_or(Error { code: "INVALID_INPUT", message: "bad path".into() })?;
            }
            if rest.iter().any(|c| c == ".." || c == ".") {
                return invalid("'..' is not allowed in a new path");
            }
            let mut c = base.canonicalize().map_err(|e| Error { code: "INVALID_INPUT", message: format!("{}: {e}", base.display()) })?;
            for part in rest.iter().rev() {
                c.push(part);
            }
            c
        };
        let canon = clean(&canon);
        if roots.iter().any(|r| canon.starts_with(clean(r))) {
            Ok(canon)
        } else {
            fail("INVALID_INPUT", format!("{} is outside the folders granted for {what}", canon.display()))
        }
    }
    pub fn readable(&self, p: &str) -> Result<PathBuf> {
        Self::inside(p, &self.read, "reading", true)
    }
    pub fn writable(&self, p: &str) -> Result<PathBuf> {
        Self::inside(p, &self.write, "writing", false)
    }
}

/// A path without the `\\?\` prefix Windows adds when canonicalising.
pub fn clean(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    PathBuf::from(s.strip_prefix("\\\\?\\").unwrap_or(&s))
}

/// True when the Core marked this input as approved (only `aurioun approve` does).
pub fn approved(input: &Value) -> bool {
    input.get("_approved") == Some(&Value::Bool(true))
}

/// The answer a tool gives instead of acting, when approval is required.
pub fn needs_approval(plan: Value) -> Result {
    Ok(json!({"needs_approval": true, "plan": plan}))
}

/// Copy `path` into the backups folder before it is changed. Returns the backup path.
pub fn backup(grant: &Grant, path: &Path) -> Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let dir = grant.backups_dir().ok_or(Error { code: "NOT_READY", message: "no backups folder".into() })?;
    std::fs::create_dir_all(&dir).map_err(|e| Error { code: "INTERNAL", message: e.to_string() })?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("{stamp}-{}", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    let dest = dir.join(name);
    std::fs::copy(path, &dest).map_err(|e| Error { code: "INTERNAL", message: format!("backup failed: {e}") })?;
    Ok(Some(dest))
}

pub fn str_field<'a>(input: &'a Value, k: &str) -> Result<&'a str> {
    input.get(k).and_then(Value::as_str).ok_or(Error { code: "INVALID_INPUT", message: format!("'{k}' (string) is required") })
}
