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
use std::time::{Duration, Instant};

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

fn wire_code(code: &str) -> &'static str {
    match code {
        "BAD_REQUEST" => "BAD_REQUEST",
        "UNKNOWN_CAPABILITY" => "UNKNOWN_CAPABILITY",
        "INVALID_INPUT" => "INVALID_INPUT",
        "NOT_READY" => "NOT_READY",
        "INTERNAL" => "INTERNAL",
        "TIMEOUT" => "TIMEOUT",
        "CRASHED" => "CRASHED",
        "UNAVAILABLE" => "UNAVAILABLE",
        "RESOURCE_EXHAUSTED" => "RESOURCE_EXHAUSTED",
        "NOT_FOUND" => "NOT_FOUND",
        "CONFLICT" => "CONFLICT",
        "INCOMPATIBLE" => "INCOMPATIBLE",
        _ => "INTERNAL",
    }
}

/// Write side shared with background threads (events).
#[derive(Clone)]
pub struct Out(Arc<Mutex<Box<dyn Write + Send>>>);

impl Out {
    fn new(w: impl Write + Send + 'static) -> Self {
        Out(Arc::new(Mutex::new(Box::new(w))))
    }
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
    /// When the Core gives up on this invoke (`deadline_ms` in the invoke request).
    deadline: Option<Instant>,
}

impl Core<'_> {
    /// Milliseconds left before the Core gives up on this invoke, when it declared a
    /// deadline. A component that does optional work (a second opinion from the language
    /// model, say) should stop before this reaches zero: the Core kills the process at
    /// the deadline instead of returning whatever was ready.
    pub fn remaining_ms(&self) -> Option<u64> {
        self.deadline.map(|d| d.saturating_duration_since(Instant::now()).as_millis() as u64)
    }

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
                let raw_code = v["error"]["code"].as_str().unwrap_or("ERROR");
                let raw_msg = v["error"]["message"].as_str().unwrap_or("");
                Err(Error {
                    code: wire_code(raw_code),
                    message: format!("{raw_code}: {raw_msg}"),
                })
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

fn elapsed_ms(t0: Instant) -> f64 {
    (t0.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0
}

fn serve_io<C: Component>(mut c: C, lines: &mut dyn Iterator<Item = String>, out: Out) {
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
        if !req.is_object() {
            out.line(&json!({"id": null, "ok": false, "error": {"code": "BAD_REQUEST", "message": "request must be a JSON object", "retryable": false}}));
            continue;
        }
        if req.get("call").is_some() {
            continue; // a late answer to a call that timed out
        }
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let op = req.get("op").and_then(Value::as_str).unwrap_or("");
        let res: Result = match op {
            "hello" => Ok(json!({"component": c.id(), "version": version(env!("CARGO_PKG_VERSION")), "protocol": 1, "capabilities": c.capabilities()})),
            "health" => Ok(json!({"status": if loaded { "ready" } else { "idle" }, "loaded": loaded, "rss_mb": null})),
            "load" => {
                let t0 = Instant::now();
                c.load(&out).map(|_| {
                    loaded = true;
                    json!({"loaded": true, "load_ms": elapsed_ms(t0)})
                })
            }
            "unload" => {
                c.unload();
                loaded = false;
                Ok(json!({"loaded": false}))
            }
            "invoke" => {
                let cap = req.get("capability").and_then(Value::as_str).unwrap_or("");
                let caps = c.capabilities();
                if !caps.is_empty() && !caps.iter().any(|&x| x == cap) {
                    fail("UNKNOWN_CAPABILITY", format!("unknown capability '{cap}'"))
                } else {
                    let r = if loaded {
                        Ok(())
                    } else {
                        let lr = c.load(&out);
                        if lr.is_ok() {
                            loaded = true;
                        }
                        lr
                    };
                    r.and_then(|_| {
                        let deadline = req
                            .get("deadline_ms")
                            .and_then(Value::as_u64)
                            .filter(|ms| *ms > 0)
                            .map(|ms| Instant::now() + Duration::from_millis(ms));
                        let mut core = Core { input: lines, out: out.clone(), next_call: 0, deadline };
                        c.invoke(cap, req.get("input").unwrap_or(&Value::Null), &mut core)
                    })
                }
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

/// Serve requests on stdin/stdout until `shutdown` or end of input.
pub fn serve<C: Component>(c: C) {
    let out = Out::new(std::io::stdout());
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines().map_while(|l| l.ok());
    serve_io(c, &mut lines, out);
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
    pub fn expert_data_dir(&self) -> Option<PathBuf> {
        self.raw
            .get("expert_data")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| self.data_dir())
    }
    pub fn backups_dir(&self) -> Option<PathBuf> {
        self.raw["backups"].as_str().map(PathBuf::from)
    }
    pub fn net(&self) -> bool {
        !self.raw["net"].is_null()
    }
    /// Whether `host` is explicitly listed in `permissions.net.hosts` (exact or `.host`
    /// suffix); empty = nothing listed.
    pub fn net_host_listed(&self, host: &str) -> bool {
        let hosts: Vec<&str> = self.raw["net"]["hosts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        self.net() && hosts.iter().any(|h| !h.is_empty() && (host == *h || host.ends_with(&format!(".{h}"))))
    }

    /// Resolve `p` (relative = first readable root) and require it inside `roots`.
    fn inside(p: &str, roots: &[PathBuf], what: &str, must_exist: bool) -> Result<PathBuf> {
        if roots.is_empty() {
            return fail("NOT_READY", format!("no folder granted for {what}"));
        }
        if p.contains('\0') {
            return invalid("bad path");
        }
        let raw = PathBuf::from(p);
        let full = if raw.is_absolute() {
            raw
        } else {
            if raw.components().any(|c| matches!(c, std::path::Component::Prefix(_) | std::path::Component::RootDir)) {
                return invalid("bad path");
            }
            roots[0].join(raw)
        };
        if let Some(canon) = roots.iter().find_map(|r| resolve_inside(r, &full, !must_exist)) {
            return Ok(canon);
        }
        if must_exist && std::fs::symlink_metadata(&full).is_err() && !full.exists() {
            return invalid(format!("{} does not exist", full.display()));
        }
        let shown = full.canonicalize().map(|c| clean(&c)).unwrap_or(full);
        fail("INVALID_INPUT", format!("{} is outside the folders granted for {what}", shown.display()))
    }
    pub fn readable(&self, p: &str) -> Result<PathBuf> {
        Self::inside(p, &self.read, "reading", true)
    }
    pub fn writable(&self, p: &str) -> Result<PathBuf> {
        Self::inside(p, &self.write, "writing", false)
    }
}

fn resolve_inside(base: &Path, target: &Path, create: bool) -> Option<PathBuf> {
    let canon_base = clean(&base.canonicalize().ok()?);
    if let Ok(c) = target.canonicalize() {
        let canon = clean(&c);
        return canon.starts_with(&canon_base).then_some(canon);
    }
    // Existing reparse point / symlink whose target failed canonicalize is dangling -> reject.
    if std::fs::symlink_metadata(target).is_ok() {
        return None;
    }
    if !create {
        return None;
    }
    let mut cur = target;
    let mut rest = Vec::new();
    let canon_parent = loop {
        if let Ok(c) = cur.canonicalize() {
            break clean(&c);
        }
        if std::fs::symlink_metadata(cur).is_ok() {
            return None;
        }
        let part = cur.file_name()?;
        if part == ".." || part == "." {
            return None;
        }
        rest.push(part.to_owned());
        cur = cur.parent()?;
    };
    if !canon_parent.starts_with(&canon_base) {
        return None;
    }
    let mut canon = canon_parent;
    for part in rest.iter().rev() {
        canon.push(part);
    }
    canon.starts_with(&canon_base).then_some(canon)
}

/// A path without the `\\?\` prefix Windows adds when canonicalising.
pub fn clean(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(unc) = s.strip_prefix("\\\\?\\UNC\\").or_else(|| s.strip_prefix("\\\\?\\unc\\")) {
        return PathBuf::from(format!("\\\\{unc}"));
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("acp-test-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn make_dir_link(link: &Path, target: &Path) -> bool {
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                return true;
            }
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|o| o.status.success())
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    #[test]
    fn clean_handles_unc_and_drive_prefixes() {
        assert_eq!(clean(Path::new(r"\\?\UNC\fileserver\share\folder\a.txt")), PathBuf::from(r"\\fileserver\share\folder\a.txt"));
        assert_eq!(clean(Path::new(r"\\?\unc\fileserver\share\a.txt")), PathBuf::from(r"\\fileserver\share\a.txt"));
        assert_eq!(clean(Path::new(r"\\?\C:\Users\alice\doc.txt")), PathBuf::from(r"C:\Users\alice\doc.txt"));
        assert_eq!(clean(Path::new(r"\\fileserver\share\a.txt")), PathBuf::from(r"\\fileserver\share\a.txt"));
    }

    #[test]
    fn grant_expert_data_dir_prefers_expert_data_then_data() {
        let g1 = Grant { raw: json!({"expert_data": "/tmp/exp", "data": "/tmp/root"}), ..Default::default() };
        assert_eq!(g1.expert_data_dir(), Some(PathBuf::from("/tmp/exp")));

        let g2 = Grant { raw: json!({"expert_data": "", "data": "/tmp/root"}), ..Default::default() };
        assert_eq!(g2.expert_data_dir(), Some(PathBuf::from("/tmp/root")));

        let g3 = Grant { raw: json!({"data": "/tmp/root"}), ..Default::default() };
        assert_eq!(g3.expert_data_dir(), Some(PathBuf::from("/tmp/root")));

        let g4 = Grant { raw: json!({}), ..Default::default() };
        assert_eq!(g4.expert_data_dir(), None);
    }

    #[test]
    fn containment_allows_valid_new_files_and_rejects_broken_or_escaping_links() {
        let tmp = temp_dir("inside");
        let base = tmp.join("granted");
        let outside = tmp.join("outside");
        let gone = tmp.join("gone");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(outside.join("secret.txt"), "top-secret").unwrap();

        let grant = Grant {
            raw: Value::Null,
            read: vec![base.clone()],
            write: vec![base.clone()],
        };

        let ok_new = grant.writable("nested/new_file.txt").expect("new nested file inside root");
        assert!(ok_new.starts_with(clean(&base.canonicalize().unwrap())));

        assert_eq!(grant.writable("../outside/evil.txt").unwrap_err().code, "INVALID_INPUT");
        assert_eq!(grant.readable("does_not_exist.txt").unwrap_err().code, "INVALID_INPUT");
        assert!(resolve_inside(&tmp.join("missing_base"), &base.join("a.txt"), true).is_none());

        let broken = base.join("broken_link");
        if make_dir_link(&broken, &gone) {
            let _ = std::fs::remove_dir(&gone);
            assert!(std::fs::symlink_metadata(&broken).is_ok());
            assert!(grant.writable("broken_link").is_err(), "broken link target must be rejected");
            assert!(grant.writable("broken_link/child.txt").is_err(), "path beneath broken link must be rejected");
            assert!(grant.readable("broken_link").is_err(), "reading broken link must be rejected");
        }

        let escaping = base.join("escape_link");
        if make_dir_link(&escaping, &outside) {
            assert!(grant.readable("escape_link/secret.txt").is_err(), "escaping link read must be rejected");
            assert!(grant.writable("escape_link/new.txt").is_err(), "escaping link write must be rejected");
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    struct ProbeComp {
        loads: Arc<AtomicUsize>,
        invokes: Arc<AtomicUsize>,
    }

    impl Component for ProbeComp {
        fn id(&self) -> &str {
            "probe"
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["probe.ping"]
        }
        fn load(&mut self, _out: &Out) -> Result<()> {
            self.loads.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(2));
            Ok(())
        }
        fn invoke(&mut self, _cap: &str, input: &Value, _core: &mut Core) -> Result {
            self.invokes.fetch_add(1, Ordering::Relaxed);
            Ok(json!({"echo": input}))
        }
    }

    #[test]
    fn serve_rejects_non_object_and_unknown_cap_before_load_and_measures_load_ms() {
        let loads = Arc::new(AtomicUsize::new(0));
        let invokes = Arc::new(AtomicUsize::new(0));
        let comp = ProbeComp { loads: Arc::clone(&loads), invokes: Arc::clone(&invokes) };

        let inputs = vec![
            "[1, 2, 3]".to_string(),
            "\"hello\"".to_string(),
            r#"{"id": 1, "op": "invoke", "capability": "nope.missing", "input": {}}"#.to_string(),
            r#"{"id": 2, "op": "load"}"#.to_string(),
            r#"{"id": 3, "op": "invoke", "capability": "probe.ping", "input": {"k": 9}}"#.to_string(),
            r#"{"id": 4, "op": "shutdown"}"#.to_string(),
        ];
        let mut iter = inputs.into_iter();
        let buf = SharedBuf::default();
        serve_io(comp, &mut iter, Out::new(buf.clone()));

        let raw = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        let resps: Vec<Value> = raw.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(resps.len(), 6);

        assert_eq!(resps[0]["ok"], false);
        assert_eq!(resps[0]["error"]["code"], "BAD_REQUEST");
        assert_eq!(resps[1]["ok"], false);
        assert_eq!(resps[1]["error"]["code"], "BAD_REQUEST");

        // Unknown capability returned UNKNOWN_CAPABILITY without triggering load() or invoke().
        assert_eq!(resps[2]["id"], 1);
        assert_eq!(resps[2]["ok"], false);
        assert_eq!(resps[2]["error"]["code"], "UNKNOWN_CAPABILITY");

        // Explicit load measured load_ms >= 0.0 and loaded once.
        assert_eq!(resps[3]["id"], 2);
        assert_eq!(resps[3]["ok"], true);
        assert_eq!(resps[3]["result"]["loaded"], true);
        assert!(resps[3]["result"]["load_ms"].as_f64().is_some_and(|ms| ms >= 0.0));

        assert_eq!(resps[4]["id"], 3);
        assert_eq!(resps[4]["ok"], true);
        assert_eq!(resps[4]["result"]["echo"]["k"], 9);

        assert_eq!(resps[5]["id"], 4);
        assert_eq!(resps[5]["ok"], true);
        assert_eq!(loads.load(Ordering::Relaxed), 1);
        assert_eq!(invokes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn core_call_preserves_error_codes() {
        let replies = vec![
            r#"{"call":1,"ok":false,"error":{"code":"NOT_READY","message":"model absent"}}"#.to_string(),
            r#"{"call":2,"ok":false,"error":{"code":"UNKNOWN_CAPABILITY","message":"missing cap"}}"#.to_string(),
            r#"{"call":3,"ok":false,"error":{"code":"UNRECOGNIZED_CODE","message":"odd"}}"#.to_string(),
            r#"{"call":4,"ok":true,"result":{"ok":42}}"#.to_string(),
        ];
        let mut iter = replies.into_iter();
        let buf = SharedBuf::default();
        let mut core = Core { input: &mut iter, out: Out::new(buf), next_call: 0, deadline: None };

        let e1 = core.call("a.b", json!({})).unwrap_err();
        assert_eq!(e1.code, "NOT_READY");
        assert!(e1.message.contains("model absent"));

        let e2 = core.call("c.d", json!({})).unwrap_err();
        assert_eq!(e2.code, "UNKNOWN_CAPABILITY");
        assert!(e2.message.contains("UNKNOWN_CAPABILITY"));

        let e3 = core.call("e.f", json!({})).unwrap_err();
        assert_eq!(e3.code, "INTERNAL");

        let ok = core.call("g.h", json!({})).unwrap();
        assert_eq!(ok["ok"], 42);
    }

    #[test]
    fn net_host_listed_denies_empty_and_matches_exact_or_subdomain() {
        let empty = Grant { raw: json!({"net": {"hosts": []}}), ..Default::default() };
        assert!(!empty.net_host_listed("example.com"));

        let listed = Grant { raw: json!({"net": {"hosts": ["example.com"]}}), ..Default::default() };
        assert!(listed.net_host_listed("example.com"));
        assert!(listed.net_host_listed("api.example.com"));
        assert!(!listed.net_host_listed("notexample.com"));

        let disabled = Grant { raw: json!({}), ..Default::default() };
        assert!(!disabled.net_host_listed("example.com"));
    }
}
