//! Permissions for components with side effects, approvals of writing actions, and the
//! audit log. See `docs/TOOLS_AND_EXPERTS.md`, section 4.
//!
//! A component declares what it needs (`"permissions": ["fs.write", "net"]`); the Core
//! starts it only when the configuration grants every one, and passes the grant to the
//! process as JSON in `AURIOUN_PERMISSIONS`, so the tool enforces it again.
//!
//! Approvals: a tool asked to write while `approval` is "required" answers
//! `{"needs_approval": true, "plan": ...}` without acting. The Core stores the request in
//! `data/approvals/<id>.json`; `approve(id)` runs it again with `"_approved": true`, a key
//! the Core removes from every other input, so neither a user request nor a component can
//! approve itself.

use crate::config::Config;
use crate::error::{err, ErrorCode, Result};
use crate::manifest::Manifest;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static PENDING_LOCK: Mutex<()> = Mutex::new(());
static NEXT_APPROVAL_SEQ: AtomicU64 = AtomicU64::new(0);

/// Key that marks an approved run; stripped from all inputs except `approve`.
pub const APPROVED_KEY: &str = "_approved";

/// Mask credentials in DB connection strings before returning config over API.
pub fn redact_connection(conn: &str) -> String {
    let mut out = conn.to_string();
    if let Some(scheme_end) = out.find("://") {
        let auth_start = scheme_end + 3;
        let authority_end = out[auth_start..]
            .find(['/', '?', '#'])
            .map(|i| auth_start + i)
            .unwrap_or(out.len());
        if let Some(at_rel) = out[auth_start..authority_end].rfind('@') {
            out.replace_range(auth_start..auth_start + at_rel, "***");
        }
    }
    if let Some(pw_idx) = out.to_ascii_lowercase().find("password=") {
        let val_start = pw_idx + "password=".len();
        let rest = &out[val_start..];
        let val_end = if let Some(q) = rest.chars().next().filter(|c| *c == '\'' || *c == '"') {
            rest[1..].find(q).map(|i| val_start + 1 + i + 1).unwrap_or(out.len())
        } else {
            rest.find(char::is_whitespace).map(|i| val_start + i).unwrap_or(out.len())
        };
        out.replace_range(val_start..val_end, "***");
    }
    out
}

fn atomic_write(path: &Path, content: &str) -> Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", NEXT_APPROVAL_SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The grant passed to a component, or an error naming what is missing.
pub fn grant_for(cfg: &Config, m: &Manifest) -> Result<Value> {
    let p = &cfg.permissions;
    let mut g = json!({"approval": p.approval});
    if m.kind == "expert" {
        g["expert_data"] = json!(cfg.data_dir.join("experts").join(&m.id));
    }
    if !m.permissions.is_empty() {
        g["data"] = json!(cfg.data_dir);
    }
    if m.permissions.iter().any(|perm| perm == "fs.write") {
        g["backups"] = json!(cfg.data_dir.join("backups"));
    }
    for perm in &m.permissions {
        match perm.as_str() {
            "fs.read" => {
                let mut roots = p.fs_read.clone();
                roots.extend(p.fs_write.iter().cloned()); // what you may write you may read
                g["fs_read"] = json!(roots);
            }
            "fs.write" if p.fs_write.is_empty() => return err(ErrorCode::NotReady, format!("'{}' needs fs.write: add folders to permissions.fs_write", m.id)),
            "fs.write" => g["fs_write"] = json!(p.fs_write),
            "net" if !p.net.enabled => return err(ErrorCode::NotReady, format!("'{}' needs network access: set permissions.net.enabled", m.id)),
            "net" => g["net"] = json!({"hosts": p.net.hosts}),
            "db" if !p.db.enabled => return err(ErrorCode::NotReady, format!("'{}' needs databases: set permissions.db.enabled", m.id)),
            "db" => g["db"] = json!({"connections": p.db.connections, "allow_writes": p.db.allow_writes}),
            "desktop" if !p.desktop.enabled => return err(ErrorCode::NotReady, format!("'{}' needs to control this PC: set permissions.desktop.enabled", m.id)),
            "desktop" => g["desktop"] = json!({"apps": p.desktop.apps}),
            "exec" if !p.exec.enabled => return err(ErrorCode::NotReady, format!("'{}' needs to run programs: set permissions.exec.enabled", m.id)),
            "exec" => g["exec"] = json!({"commands": p.exec.commands}),
            other => return err(ErrorCode::Incompatible, format!("unknown permission '{other}'")),
        }
    }
    Ok(g)
}

/// Remove the approval marker from an input that did not come from `approve`.
pub fn strip_approval(input: &Value) -> Value {
    let mut v = input.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove(APPROVED_KEY);
    }
    v
}

fn approvals_dir(cfg: &Config) -> PathBuf {
    cfg.data_dir.join("approvals")
}

fn now_iso() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    // civil date from days (same algorithm as the tools' datetime)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Store a pending action; returns its id.
pub fn store_pending(cfg: &Config, component: &str, capability: &str, input: &Value, plan: &Value) -> Result<String> {
    let dir = approvals_dir(cfg);
    std::fs::create_dir_all(&dir)?;
    let micros = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros()).unwrap_or(0);
    let seq = NEXT_APPROVAL_SEQ.fetch_add(1, Ordering::Relaxed);
    let id = format!("a{micros}{seq:04x}");
    let rec = json!({"id": id, "created": now_iso(), "component": component, "capability": capability, "input": input, "plan": plan, "state": "pending"});
    atomic_write(&dir.join(format!("{id}.json")), &serde_json::to_string_pretty(&rec)?)?;
    audit(cfg, json!({"event": "approval.requested", "id": id, "component": component, "capability": capability}));
    Ok(id)
}

pub fn list_pending(cfg: &Config) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(approvals_dir(cfg))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v["state"] == "pending")
        .collect();
    out.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    out
}

/// Take a pending action (marking it decided). Returns it for execution or rejection.
pub fn take_pending(cfg: &Config, id: &str, decision: &str) -> Result<Value> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return err(ErrorCode::BadRequest, "bad approval id");
    }
    let _guard = PENDING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = approvals_dir(cfg).join(format!("{id}.json"));
    let mut rec: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| crate::CoreError::new(ErrorCode::NotFound, format!("no approval '{id}'")))?;
    if rec["state"] != "pending" {
        return err(ErrorCode::Conflict, format!("approval '{id}' is already {}", rec["state"]));
    }
    rec["state"] = json!(decision);
    rec["decided"] = json!(now_iso());
    atomic_write(&path, &serde_json::to_string_pretty(&rec)?)?;
    audit(cfg, json!({"event": format!("approval.{decision}"), "id": id}));
    Ok(rec)
}

/// Append one line to `data/audit.jsonl`.
pub fn audit(cfg: &Config, mut entry: Value) {
    entry["at"] = json!(now_iso());
    let _ = std::fs::create_dir_all(&cfg.data_dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(cfg.data_dir.join("audit.jsonl")) {
        use std::io::Write;
        let _ = writeln!(f, "{entry}");
    }
}

pub fn now() -> String {
    now_iso()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_manifest(kind: &str, perms: Vec<String>) -> Manifest {
        serde_json::from_value(json!({
            "id": "sample-comp",
            "version": "1.0.0",
            "kind": kind,
            "protocol": 1,
            "entrypoint": {"command": "x", "args": []},
            "capabilities": [{"name": "sample.run", "description": "s", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}],
            "dependencies": {"components": [], "packages": []},
            "runtime": {"language": "rust", "requires": "native"},
            "hardware": {"cpu_features": [], "gpu": "none"},
            "memory": {"idle_mb": 1, "loaded_mb": 1},
            "execution_modes": ["process"],
            "compatibility": {"core": "*", "os": ["windows"]},
            "health": {"startup_timeout_ms": 1, "invoke_timeout_ms": 1},
            "errors": {"on_crash": "restart", "max_restarts": 1},
            "permissions": perms
        })).unwrap()
    }

    #[test]
    fn redact_connection_masks_credentials() {
        assert_eq!(redact_connection("postgres://alice:s3cr3t@db.local:5432/app"), "postgres://***@db.local:5432/app");
        assert_eq!(redact_connection("postgres://user:p@ss%2Fw@host/db?sslmode=require"), "postgres://***@host/db?sslmode=require");
        assert_eq!(redact_connection("host=localhost dbname=app password=secret user=bob"), "host=localhost dbname=app password=*** user=bob");
        assert_eq!(redact_connection("sqlite:data/app.db"), "sqlite:data/app.db");
    }

    #[test]
    fn unprivileged_components_get_scoped_grant_only() {
        let mut cfg = Config::default();
        cfg.data_dir = PathBuf::from("E:/tmp/data");
        cfg.permissions.fs_write = vec![PathBuf::from("E:/tmp/files")];

        let bare_tool = test_manifest("tool", vec![]);
        let g = grant_for(&cfg, &bare_tool).unwrap();
        assert!(g.get("data").is_none());
        assert!(g.get("backups").is_none());
        assert!(g.get("expert_data").is_none());

        let bare_expert = test_manifest("expert", vec![]);
        let ge = grant_for(&cfg, &bare_expert).unwrap();
        assert!(ge.get("data").is_none());
        assert!(ge.get("backups").is_none());
        assert!(ge["expert_data"].as_str().unwrap().ends_with("sample-comp"));

        let writer = test_manifest("tool", vec!["fs.write".into()]);
        let gw = grant_for(&cfg, &writer).unwrap();
        assert!(gw.get("data").is_some());
        assert!(gw.get("backups").is_some());
    }

    #[test]
    fn concurrent_take_pending_succeeds_at_most_once() {
        let base = std::env::temp_dir().join(format!("aco-perm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mut cfg = Config::default();
        cfg.data_dir = base.clone();
        let id = store_pending(&cfg, "fs", "file.write", &json!({"path": "x"}), &json!({"summary": "write"})).unwrap();
        let results: Vec<Result<Value>> = std::thread::scope(|s| {
            (0..8).map(|_| s.spawn(|| take_pending(&cfg, &id, "approved"))).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(results.iter().filter(|r| r.is_err()).count(), 7);
        let _ = std::fs::remove_dir_all(&base);
    }
}
