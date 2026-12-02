//! Event-sourced feedback queue, verification, rejection, and package promotion.
//!
//! Reads `<data>/experts/real-estate/feedback.jsonl` (falling back to `<data>/feedback.jsonl`).
//! Never rewrites `feedback.jsonl` in place: `verify` and `reject` append events to the same file,
//! and `promote` writes a new immutable `experts/listing-rules/<version>` package directory with
//! generated regression cases.

use crate::config::Config;
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::permissions;
use crate::sha256::Sha256;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Verified,
    Rejected,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Verified => "verified",
            State::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone)]
struct FeedbackItem {
    id: String,
    at: u64,
    verified_at: u64,
    source: String,
    text: String,
    field: String,
    old_value: Value,
    new_value: Value,
    reason: Option<String>,
    state: State,
    confirmations: Vec<String>,
}

struct ParsedLog {
    path: Option<PathBuf>,
    items: Vec<FeedbackItem>,
    malformed: usize,
}

/// Deterministic 16-hex-char id for a normalized `(text, field, chosen)` correction.
/// Matches `experts-src/real-estate/src/main.rs::correction_id` byte for byte.
pub fn correction_id(text: &str, field: &str, chosen: &Value) -> String {
    let norm_text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let norm_field = field.trim();
    let norm_chosen = match chosen {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    };
    let mut h = Sha256::default();
    h.update(format!("{norm_text}\0{norm_field}\0{norm_chosen}").as_bytes());
    let hex = h.hex();
    hex[..16].to_string()
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn resolve_feedback_path(cfg: &Config) -> Result<Option<PathBuf>> {
    let primary = cfg.data_dir.join("experts").join("real-estate").join("feedback.jsonl");
    if is_symlink(&primary) {
        return err(ErrorCode::InvalidInput, "feedback file cannot be a symlink");
    }
    if primary.exists() {
        return Ok(Some(primary));
    }
    let fallback = cfg.data_dir.join("feedback.jsonl");
    if is_symlink(&fallback) {
        return err(ErrorCode::InvalidInput, "feedback file cannot be a symlink");
    }
    if fallback.exists() {
        return Ok(Some(fallback));
    }
    Ok(None)
}

pub(crate) fn is_operator(actor: &str) -> bool {
    let a = actor.trim();
    a.eq_ignore_ascii_case("operator") || a.to_ascii_lowercase().starts_with("operator:")
}

fn load_log(cfg: &Config) -> Result<ParsedLog> {
    let Some(path) = resolve_feedback_path(cfg)? else {
        return Ok(ParsedLog { path: None, items: Vec::new(), malformed: 0 });
    };
    let content = std::fs::read_to_string(&path)?;
    let mut items: Vec<FeedbackItem> = Vec::new();
    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    let mut malformed = 0usize;

    for raw in content.lines() {
        if raw.trim().is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(raw) else {
            malformed += 1;
            continue;
        };
        let Some(obj) = val.as_object() else {
            malformed += 1;
            continue;
        };

        if let Some(kind) = obj.get("kind").and_then(Value::as_str) {
            match kind {
                "verified" | "rejected" => {
                    let Some(target) = obj.get("of").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                        malformed += 1;
                        continue;
                    };
                    let actor = obj.get("actor").and_then(Value::as_str).unwrap_or("operator").trim();
                    let at = obj.get("at").and_then(Value::as_u64).unwrap_or(0);
                    let reason = obj.get("reason").and_then(Value::as_str).map(String::from);
                    if let Some(&idx) = index_by_id.get(target) {
                        let item = &mut items[idx];
                        if kind == "rejected" {
                            item.state = State::Rejected;
                            item.confirmations.clear();
                            if reason.is_some() {
                                item.reason = reason;
                            }
                        } else if !actor.eq_ignore_ascii_case(&item.source) {
                            if is_operator(actor) {
                                item.state = State::Verified;
                                item.verified_at = at;
                            } else {
                                if !item.confirmations.iter().any(|a| a.eq_ignore_ascii_case(actor)) {
                                    item.confirmations.push(actor.to_string());
                                }
                                if item.confirmations.len() >= 2 {
                                    item.state = State::Verified;
                                    item.verified_at = at;
                                }
                            }
                        }
                    }
                    continue;
                }
                _ => {
                    malformed += 1;
                    continue;
                }
            }
        }

        // Correction record (1.2.0 or 1.3.0+ with explicit `id`).
        let Some(text) = obj.get("text").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            malformed += 1;
            continue;
        };
        let Some(corrections) = obj.get("corrections").and_then(Value::as_array).filter(|a| !a.is_empty()) else {
            malformed += 1;
            continue;
        };
        let at = obj.get("at").and_then(Value::as_u64).unwrap_or(0);
        let source = obj.get("source").and_then(Value::as_str).unwrap_or("unknown").trim().to_string();
        let explicit_id = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());

        for c in corrections {
            let Some(field) = c.get("field").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                malformed += 1;
                continue;
            };
            let new_value = c.get("chosen").cloned().unwrap_or(Value::Null);
            let old_value = c
                .get("old_value")
                .or_else(|| c.get("previous"))
                .or_else(|| c.get("was"))
                .cloned()
                .unwrap_or(Value::Null);
            let reason = c.get("reason").and_then(Value::as_str).map(String::from);
            let id = match explicit_id {
                Some(eid) if corrections.len() == 1 => eid.to_string(),
                _ => correction_id(text, field, &new_value),
            };
            if index_by_id.contains_key(&id) {
                continue;
            }
            let idx = items.len();
            index_by_id.insert(id.clone(), idx);
            items.push(FeedbackItem {
                id,
                at,
                verified_at: 0,
                source: source.clone(),
                text: text.to_string(),
                field: field.to_string(),
                old_value,
                new_value,
                reason,
                state: State::Pending,
                confirmations: Vec::new(),
            });
        }
    }

    Ok(ParsedLog { path: Some(path), items, malformed })
}

/// Read-only listing of corrections whose latest state is `pending`.
pub fn queue(cfg: &Config) -> Result<Value> {
    let parsed = load_log(cfg)?;
    let pending: Vec<Value> = parsed
        .items
        .iter()
        .filter(|i| i.state == State::Pending)
        .map(|i| {
            json!({
                "id": i.id,
                "text": i.text,
                "field": i.field,
                "old_value": i.old_value,
                "new_value": i.new_value,
                "source": i.source,
                "at": i.at,
                "confirmations": i.confirmations.len(),
            })
        })
        .collect();
    Ok(json!({
        "items": pending,
        "pending": pending.len(),
        "total": parsed.items.len(),
        "malformed": parsed.malformed,
    }))
}

fn append_event(path: &Path, event: &Value) -> Result<()> {
    if is_symlink(path) {
        return err(ErrorCode::InvalidInput, "feedback file cannot be a symlink");
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{event}")?;
    Ok(())
}

/// Append a `verified` event for `id`.
/// Requires either `operator` or two independent non-self confirmations.
/// Refuses if `actor` matches the correction's `source` component.
pub fn verify(cfg: &Config, id: &str, reason: &str, actor: &str) -> Result<Value> {
    let id = id.trim();
    let reason = reason.trim();
    let actor = actor.trim();
    if id.is_empty() {
        return err(ErrorCode::BadRequest, "feedback id is required");
    }
    if reason.is_empty() {
        return err(ErrorCode::BadRequest, "reason is required");
    }
    if actor.is_empty() {
        return err(ErrorCode::BadRequest, "actor is required");
    }

    let parsed = load_log(cfg)?;
    let Some(path) = parsed.path else {
        return err(ErrorCode::NotFound, format!("feedback id '{id}' not found"));
    };
    let Some(item) = parsed.items.iter().find(|i| i.id == id) else {
        return err(ErrorCode::NotFound, format!("feedback id '{id}' not found"));
    };

    if actor.eq_ignore_ascii_case(&item.source) {
        return err(
            ErrorCode::InvalidInput,
            format!("component '{actor}' cannot verify its own output (source: '{}')", item.source),
        );
    }
    if !is_operator(actor) && item.confirmations.iter().any(|a| a.eq_ignore_ascii_case(actor)) {
        return err(
            ErrorCode::InvalidInput,
            format!("actor '{actor}' has already confirmed '{id}'"),
        );
    }

    let stamp = now_secs();
    let ev = json!({
        "kind": "verified",
        "of": id,
        "at": stamp,
        "actor": actor,
        "reason": reason,
    });
    append_event(&path, &ev)?;

    let new_confirmations = if is_operator(actor) {
        item.confirmations.len()
    } else {
        item.confirmations.len() + 1
    };
    let new_state = if is_operator(actor) || new_confirmations >= 2 {
        State::Verified
    } else {
        State::Pending
    };

    permissions::audit(
        cfg,
        json!({
            "event": "feedback.verify",
            "id": id,
            "actor": actor,
            "reason": reason,
            "state": new_state.as_str(),
        }),
    );

    Ok(json!({
        "id": id,
        "state": new_state.as_str(),
        "actor": actor,
        "reason": reason,
        "confirmations": new_confirmations,
    }))
}

/// Append a `rejected` event for `id`.
pub fn reject(cfg: &Config, id: &str, reason: &str, actor: &str) -> Result<Value> {
    let id = id.trim();
    let reason = reason.trim();
    let actor = actor.trim();
    if id.is_empty() {
        return err(ErrorCode::BadRequest, "feedback id is required");
    }
    if reason.is_empty() {
        return err(ErrorCode::BadRequest, "reason is required");
    }
    if actor.is_empty() {
        return err(ErrorCode::BadRequest, "actor is required");
    }

    let parsed = load_log(cfg)?;
    let Some(path) = parsed.path else {
        return err(ErrorCode::NotFound, format!("feedback id '{id}' not found"));
    };
    if !parsed.items.iter().any(|i| i.id == id) {
        return err(ErrorCode::NotFound, format!("feedback id '{id}' not found"));
    }

    let stamp = now_secs();
    let ev = json!({
        "kind": "rejected",
        "of": id,
        "at": stamp,
        "actor": actor,
        "reason": reason,
    });
    append_event(&path, &ev)?;

    permissions::audit(
        cfg,
        json!({
            "event": "feedback.reject",
            "id": id,
            "actor": actor,
            "reason": reason,
            "state": "rejected",
        }),
    );

    Ok(json!({
        "id": id,
        "state": "rejected",
        "actor": actor,
        "reason": reason,
    }))
}

/// Parse `--since` as `all`/`0`, unix seconds, or `YYYY-MM-DD` (UTC midnight).
fn parse_since(since: &str) -> Result<u64> {
    let s = since.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("all") {
        return Ok(0);
    }
    if let Ok(ts) = s.parse::<u64>() {
        return Ok(ts);
    }
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() == 3 {
        if let (Ok(y), Ok(m), Ok(d)) = (parts[0].parse::<i64>(), parts[1].parse::<u32>(), parts[2].parse::<u32>()) {
            if (1..=12).contains(&m) && (1..=31).contains(&d) {
                // Howard Hinnant's civil-from-epoch inverse: days since 1970-01-01.
                let y_adj = y - if m <= 2 { 1 } else { 0 };
                let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
                let yoe = (y_adj - era * 400) as u64;
                let m_adj = if m > 2 { m - 3 } else { m + 9 } as u64;
                let doy = (153 * m_adj + 2) / 5 + (d as u64) - 1;
                let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
                let days = era * 146097 + (doe as i64) - 719468;
                return Ok(days.max(0) as u64 * 86400);
            }
        }
    }
    err(ErrorCode::BadRequest, format!("invalid --since date '{since}'; expected YYYY-MM-DD, unix timestamp, or 'all'"))
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut parts = s.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Versions already published: every line of `HISTORY` and `ACTIVE`, plus every
/// `major.minor.patch` directory on disk. This replaces the old hardcoded skips.
fn known_versions(base_dir: &Path) -> std::collections::HashSet<String> {
    let mut known = std::collections::HashSet::new();
    for file in ["HISTORY", "ACTIVE"] {
        if let Ok(text) = std::fs::read_to_string(base_dir.join(file)) {
            for line in text.lines() {
                let v = line.trim();
                if parse_version(v).is_some() {
                    known.insert(v.to_string());
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(base_dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                if let Some(name) = entry.file_name().to_str() {
                    if parse_version(name).is_some() {
                        known.insert(name.to_string());
                    }
                }
            }
        }
    }
    known
}

/// Bump the patch of `current` until it names no known version. Pure: the caller
/// supplies the set, so the rule is unit-testable without touching the filesystem.
fn next_free_patch(current: &str, known: &std::collections::HashSet<String>) -> Result<String> {
    let (major, minor, start) = parse_version(current)
        .ok_or_else(|| CoreError::new(ErrorCode::Internal, format!("unexpected version '{current}'")))?;
    let mut patch = start;
    loop {
        patch += 1;
        let cand = format!("{major}.{minor}.{patch}");
        if !known.contains(&cand) {
            return Ok(cand);
        }
    }
}

fn next_patch_version(base_dir: &Path, current: &str) -> Result<String> {
    next_free_patch(current, &known_versions(base_dir))
}

/// Promote verified corrections since `since` into a new `experts/listing-rules/<version>` package.
/// Never edits an existing package in place; never promotes `pending` or `rejected` corrections.
pub fn promote(cfg: &Config, root: &Path, since: &str, actor: &str) -> Result<Value> {
    let actor = actor.trim();
    if actor.is_empty() {
        return err(ErrorCode::BadRequest, "actor is required");
    }
    let since_ts = parse_since(since)?;
    let parsed = load_log(cfg)?;

    let mut verified: Vec<&FeedbackItem> = Vec::new();
    let mut rejected_count = 0usize;
    let mut pending_count = 0usize;
    for item in &parsed.items {
        match item.state {
            State::Verified => {
                let effective_ts = item.verified_at.max(item.at);
                if effective_ts >= since_ts {
                    verified.push(item);
                }
            }
            State::Rejected => rejected_count += 1,
            State::Pending => pending_count += 1,
        }
    }

    if verified.is_empty() {
        return Ok(json!({
            "promoted": 0,
            "skipped_rejected": rejected_count,
            "skipped_pending": pending_count,
            "version_bump": Value::Null,
            "files_written": [],
        }));
    }

    let pkg_base = root.join("experts").join("listing-rules");
    let active_file = pkg_base.join("ACTIVE");
    let prev_version = std::fs::read_to_string(&active_file)
        .map_err(|_| CoreError::new(ErrorCode::NotFound, format!("missing {}", active_file.display())))?
        .trim()
        .to_string();
    let prev_dir = pkg_base.join(&prev_version);
    if !prev_dir.is_dir() {
        return err(ErrorCode::NotFound, format!("active package dir '{}' not found", prev_dir.display()));
    }

    let new_version = next_patch_version(&pkg_base, &prev_version)?;
    let new_dir = pkg_base.join(&new_version);
    copy_dir_all(&prev_dir, &new_dir)?;

    let mut files_written: Vec<String> = Vec::new();

    // Update component.json version & description in the new version directory only.
    let comp_path = new_dir.join("component.json");
    let mut comp: Value = serde_json::from_str(&std::fs::read_to_string(&comp_path)?)?;
    comp["version"] = json!(new_version);
    let old_desc = comp.get("description").and_then(Value::as_str).unwrap_or("");
    comp["description"] = json!(format!("{new_version}: promoted {} verified feedback correction(s). {old_desc}", verified.len()));
    std::fs::write(&comp_path, serde_json::to_string_pretty(&comp)? + "\n")?;
    files_written.push(format!("experts/listing-rules/{new_version}/component.json"));

    // Write model/promoted-corrections.json.
    let model_dir = new_dir.join("model");
    std::fs::create_dir_all(&model_dir)?;
    let rules_json: Vec<Value> = verified
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "text": i.text,
                "field": i.field,
                "value": i.new_value,
                "source": i.source,
            })
        })
        .collect();
    let promoted_path = model_dir.join("promoted-corrections.json");
    std::fs::write(
        &promoted_path,
        serde_json::to_string_pretty(&json!({"version": new_version, "rules": rules_json}))? + "\n",
    )?;
    files_written.push(format!("experts/listing-rules/{new_version}/model/promoted-corrections.json"));

    // Write tests/promoted_regression.jsonl pairing each promoted case with an unchanged baseline case.
    let tests_dir = new_dir.join("tests");
    std::fs::create_dir_all(&tests_dir)?;
    let regression_path = tests_dir.join("promoted_regression.jsonl");
    let mut reg_lines: Vec<String> = Vec::new();
    for item in &verified {
        let mut expected = serde_json::Map::new();
        expected.insert(item.field.clone(), item.new_value.clone());
        reg_lines.push(serde_json::to_string(&json!({
            "kind": "promoted",
            "id": item.id,
            "text": item.text,
            "expected": Value::Object(expected),
        }))?);
    }
    // Pair with unchanged baseline cases that must continue to pass.
    reg_lines.push(serde_json::to_string(&json!({
        "kind": "baseline",
        "text": "فيلا للبيع في وهران 300م",
        "expected": {"property_type": "فيلا", "location": "وهران", "area_m2": 300.0},
    }))?);
    std::fs::write(&regression_path, reg_lines.join("\n") + "\n")?;
    files_written.push(format!("experts/listing-rules/{new_version}/tests/promoted_regression.jsonl"));

    // Update ACTIVE and HISTORY.
    std::fs::write(&active_file, format!("{new_version}\n"))?;
    files_written.push("experts/listing-rules/ACTIVE".to_string());
    let history_file = pkg_base.join("HISTORY");
    let mut hist = std::fs::read_to_string(&history_file).unwrap_or_default();
    if !hist.is_empty() && !hist.ends_with('\n') {
        hist.push('\n');
    }
    hist.push_str(&format!("{new_version}\n"));
    std::fs::write(&history_file, hist)?;
    files_written.push("experts/listing-rules/HISTORY".to_string());

    let promoted_ids: Vec<&str> = verified.iter().map(|i| i.id.as_str()).collect();
    permissions::audit(
        cfg,
        json!({
            "event": "feedback.promote",
            "actor": actor,
            "from": prev_version,
            "to": new_version,
            "count": verified.len(),
            "ids": promoted_ids,
        }),
    );

    Ok(json!({
        "promoted": verified.len(),
        "skipped_rejected": rejected_count,
        "skipped_pending": pending_count,
        "from_version": prev_version,
        "to_version": new_version,
        "version_bump": format!("{prev_version} -> {new_version}"),
        "files_written": files_written,
        "ids": promoted_ids,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cfg(name: &str) -> (PathBuf, Config) {
        let root = std::env::temp_dir().join(format!(
            "aco-fb-{name}-{}",
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let mut cfg = Config::load(&root, None).unwrap();
        cfg.data_dir = data;
        (root, cfg)
    }

    #[test]
    fn missing_file_returns_empty_queue_without_error() {
        let (root, cfg) = temp_cfg("missing");
        let q = queue(&cfg).unwrap();
        assert_eq!(q["pending"], 0);
        assert_eq!(q["malformed"], 0);
        assert_eq!(q["items"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn malformed_lines_are_skipped_with_count_and_1_2_0_lines_load() {
        let (root, cfg) = temp_cfg("malformed");
        let exp = cfg.data_dir.join("experts").join("real-estate");
        std::fs::create_dir_all(&exp).unwrap();
        let legacy = json!({
            "at": 1700000000u64,
            "source": "crm-ui",
            "text": "أرض فلاحية 500م في متليلي",
            "corrections": [{"field": "property_type", "chosen": "أرض", "old_value": "فيلا"}]
        });
        std::fs::write(
            exp.join("feedback.jsonl"),
            format!("not-json\n{legacy}\n{{\"kind\":\"verified\"}}\n"),
        ).unwrap();

        let q = queue(&cfg).unwrap();
        assert_eq!(q["malformed"], 2);
        assert_eq!(q["pending"], 1);
        let item = &q["items"][0];
        assert_eq!(item["text"], "أرض فلاحية 500م في متليلي");
        assert_eq!(item["field"], "property_type");
        assert_eq!(item["old_value"], "فيلا");
        assert_eq!(item["new_value"], "أرض");
        assert_eq!(item["source"], "crm-ui");
        assert!(!item["id"].as_str().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn component_cannot_verify_itself_and_two_independent_confirmations_verify() {
        let (root, cfg) = temp_cfg("self-verify");
        let exp = cfg.data_dir.join("experts").join("real-estate");
        std::fs::create_dir_all(&exp).unwrap();
        let text = "دار 120م في غرداية";
        let id = correction_id(text, "property_type", &json!("منزل"));
        let rec = json!({
            "id": id,
            "at": 1700000000u64,
            "source": "listing-classifier",
            "text": text,
            "corrections": [{"field": "property_type", "chosen": "منزل"}]
        });
        std::fs::write(exp.join("feedback.jsonl"), format!("{rec}\n")).unwrap();

        // A3: component matching `source` is refused.
        let err = verify(&cfg, &id, "looks right", "listing-classifier").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);

        // First independent confirmation keeps it pending.
        let v1 = verify(&cfg, &id, "confirmed by llm", "llm-local").unwrap();
        assert_eq!(v1["state"], "pending");
        assert_eq!(queue(&cfg).unwrap()["pending"], 1);

        // Duplicate confirmation by same component is refused.
        assert!(verify(&cfg, &id, "again", "llm-local").is_err());

        // Second independent confirmation verifies it and removes it from pending queue.
        let v2 = verify(&cfg, &id, "confirmed by rules", "real-estate").unwrap();
        assert_eq!(v2["state"], "verified");
        assert_eq!(queue(&cfg).unwrap()["pending"], 0);

        // Audit log has records naming the actors.
        let audit = std::fs::read_to_string(cfg.data_dir.join("audit.jsonl")).unwrap();
        assert!(audit.contains("feedback.verify"));
        assert!(audit.contains("llm-local"));
        assert!(audit.contains("real-estate"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reject_excludes_from_promote_and_promote_creates_new_version() {
        let (root, cfg) = temp_cfg("promote");
        let exp = cfg.data_dir.join("experts").join("real-estate");
        std::fs::create_dir_all(&exp).unwrap();

        // Set up a minimal experts/listing-rules/2.12.0 package in temp root.
        let v212 = root.join("experts").join("listing-rules").join("2.12.0");
        std::fs::create_dir_all(v212.join("model")).unwrap();
        std::fs::write(root.join("experts").join("listing-rules").join("ACTIVE"), "2.12.0\n").unwrap();
        std::fs::write(root.join("experts").join("listing-rules").join("HISTORY"), "2.12.0\n").unwrap();
        std::fs::write(v212.join("component.json"), r#"{"id":"listing-rules","version":"2.12.0","description":"prev"}"#).unwrap();

        let id_ok = correction_id("دار عائلية 150م", "property_type", &json!("فيلا"));
        let id_rej = correction_id("ارض 200م", "property_type", &json!("شقة"));
        let r1 = json!({"id": id_ok, "at": 1700000100u64, "source": "crm-ui", "text": "دار عائلية 150م", "corrections": [{"field": "property_type", "chosen": "فيلا"}]});
        let r2 = json!({"id": id_rej, "at": 1700000100u64, "source": "crm-ui", "text": "ارض 200م", "corrections": [{"field": "property_type", "chosen": "شقة"}]});
        std::fs::write(exp.join("feedback.jsonl"), format!("{r1}\n{r2}\n")).unwrap();

        assert_eq!(verify(&cfg, &id_ok, "operator verified", "operator").unwrap()["state"], "verified");
        assert_eq!(reject(&cfg, &id_rej, "wrong type", "operator").unwrap()["state"], "rejected");

        let prom = promote(&cfg, &root, "2023-01-01", "operator").unwrap();
        assert_eq!(prom["promoted"], 1);
        assert_eq!(prom["to_version"], "2.12.1");

        // 2.12.0 untouched; 2.12.1 has only id_ok, not id_rej.
        assert!(!v212.join("model").join("promoted-corrections.json").exists());
        let promoted_json = std::fs::read_to_string(
            root.join("experts").join("listing-rules").join("2.12.1").join("model").join("promoted-corrections.json"),
        ).unwrap();
        assert!(promoted_json.contains(&id_ok));
        assert!(!promoted_json.contains(&id_rej));

        let reg = std::fs::read_to_string(
            root.join("experts").join("listing-rules").join("2.12.1").join("tests").join("promoted_regression.jsonl"),
        ).unwrap();
        assert!(reg.contains("دار عائلية 150م"));
        assert!(reg.contains("فيلا للبيع في وهران 300م"));
        assert!(!reg.contains(&id_rej));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn next_patch_version_skips_every_version_named_in_history_active_or_on_disk() {
        // Pure rule: every version in the supplied set is skipped, regardless of which
        // ones the old code hardcoded.
        let known: std::collections::HashSet<String> =
            ["3.0.1", "3.0.3"].iter().map(|s| s.to_string()).collect();
        assert_eq!(next_free_patch("3.0.0", &known).unwrap(), "3.0.2");
        assert_eq!(next_free_patch("3.0.3", &known).unwrap(), "3.0.4");

        // Filesystem rule: HISTORY, ACTIVE and existing package directories all count.
        let base = std::env::temp_dir().join(format!(
            "aco-fb-versions-{}",
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("HISTORY"), "2.11.0\n2.12.0\n2.12.1\n").unwrap();
        std::fs::write(base.join("ACTIVE"), "2.12.1\n").unwrap();
        std::fs::create_dir_all(base.join("2.12.2")).unwrap();
        assert_eq!(next_patch_version(&base, "2.12.1").unwrap(), "2.12.3");

        assert!(next_patch_version(&base, "not-a-version").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn promotion_writes_component_model_and_regression_for_a_verified_case() {
        // A5: seed one verified correction, promote against a temp root, and prove the new
        // version directory carries the bumped component.json, the promoted model and the
        // generated regression case (the previous version stays untouched).
        let (root, cfg) = temp_cfg("a5-e2e");
        let exp = cfg.data_dir.join("experts").join("real-estate");
        std::fs::create_dir_all(&exp).unwrap();

        let pkg_base = root.join("experts").join("listing-rules");
        let prev_dir = pkg_base.join("2.12.0");
        std::fs::create_dir_all(prev_dir.join("model")).unwrap();
        std::fs::write(pkg_base.join("ACTIVE"), "2.12.0\n").unwrap();
        std::fs::write(pkg_base.join("HISTORY"), "2.11.0\n2.12.0\n").unwrap();
        std::fs::write(
            prev_dir.join("component.json"),
            r#"{"id":"listing-rules","version":"2.12.0","description":"prev"}"#,
        ).unwrap();

        let text = "دار عائلية 150م";
        let id = correction_id(text, "property_type", &json!("فيلا"));
        let rec = json!({
            "id": id,
            "at": 1700000100u64,
            "source": "crm-ui",
            "text": text,
            "corrections": [{"field": "property_type", "chosen": "فيلا"}]
        });
        std::fs::write(exp.join("feedback.jsonl"), format!("{rec}\n")).unwrap();
        assert_eq!(verify(&cfg, &id, "operator verified", "operator").unwrap()["state"], "verified");

        let prom = promote(&cfg, &root, "all", "operator").unwrap();
        assert_eq!(prom["promoted"], 1);
        assert_eq!(prom["to_version"], "2.12.1");
        let new_dir = pkg_base.join(prom["to_version"].as_str().unwrap());

        let comp: Value =
            serde_json::from_str(&std::fs::read_to_string(new_dir.join("component.json")).unwrap()).unwrap();
        assert_eq!(comp["version"], "2.12.1");
        assert!(comp["description"].as_str().unwrap().contains("promoted 1 verified"));

        let model: Value = serde_json::from_str(
            &std::fs::read_to_string(new_dir.join("model").join("promoted-corrections.json")).unwrap(),
        ).unwrap();
        assert_eq!(model["version"], "2.12.1");
        assert_eq!(model["rules"][0]["id"], id);

        let reg = std::fs::read_to_string(new_dir.join("tests").join("promoted_regression.jsonl")).unwrap();
        let first: Value = serde_json::from_str(reg.lines().next().unwrap()).unwrap();
        assert_eq!(first["kind"], "promoted");
        assert_eq!(first["id"], id);
        assert_eq!(first["expected"]["property_type"], "فيلا");
        assert!(reg.contains("فيلا للبيع في وهران 300م"));

        // The previous package is never edited in place.
        assert!(!prev_dir.join("model").join("promoted-corrections.json").exists());
        assert!(!prev_dir.join("tests").join("promoted_regression.jsonl").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
