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
use std::path::PathBuf;

/// Key that marks an approved run; stripped from all inputs except `approve`.
pub const APPROVED_KEY: &str = "_approved";

/// The grant passed to a component, or an error naming what is missing.
pub fn grant_for(cfg: &Config, m: &Manifest) -> Result<Value> {
    let p = &cfg.permissions;
    let mut g = json!({"approval": p.approval, "backups": cfg.data_dir.join("backups"), "data": cfg.data_dir});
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
    let id = format!("a{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros()).unwrap_or(0));
    let rec = json!({"id": id, "created": now_iso(), "component": component, "capability": capability, "input": input, "plan": plan, "state": "pending"});
    std::fs::write(dir.join(format!("{id}.json")), serde_json::to_string_pretty(&rec)?)?;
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
    std::fs::write(&path, serde_json::to_string_pretty(&rec)?)?;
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
