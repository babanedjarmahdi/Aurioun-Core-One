//! Running capabilities, shared by every caller: a user request (CLI, API, MCP), a
//! component calling the Core (ACP `call`), an event rule, an approval.
//!
//! One path for all of them, so schema checks, approvals and the audit log can never be
//! bypassed by calling "from inside".

use crate::config::{Config, EventRule};
use crate::error::{err, ErrorCode, Result};
use crate::permissions::{self, APPROVED_KEY};
use crate::registry::{self, Entry};
use crate::schema;
use crate::supervisor::Supervisor;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Mutex};

/// Who is asking, for provider choice and the audit log.
#[derive(Clone, Default)]
pub struct Caller<'a> {
    /// Component making the call (excluded as provider when `provider` is None), or None for a user.
    pub component: Option<&'a str>,
    /// Restrict to this provider.
    pub provider: Option<&'a str>,
    pub depth: u32,
    /// Set only by `approve`: the input may carry the approval marker.
    pub approved: bool,
    /// Active caller chain used to detect and reject `A -> B -> A` re-entrant cycles.
    pub stack: &'a [String],
}

pub fn run(cfg: &Config, sup: &Supervisor, entries: &[Entry], capability: &str, input: &Value, who: &Caller) -> Result<Value> {
    let mut providers = registry::providers(entries, capability);
    if let Some(c) = who.provider {
        providers.retain(|e| e.id == c);
    } else if let Some(c) = who.component {
        providers.retain(|e| e.id != c);
    }
    providers.sort_by_key(|e| {
        let open = sup.is_circuit_open(&e.id);
        let is_fallback = e
            .manifest
            .as_ref()
            .and_then(|m| m.capabilities.iter().find(|c| c.name == capability))
            .and_then(|c| c.routing.as_ref())
            .is_some_and(|r| r.fallback);
        (open, is_fallback, e.id.as_str())
    });
    let Some(entry) = providers.first().copied() else {
        return err(ErrorCode::UnknownCapability, format!("no usable component offers '{capability}'"));
    };
    let m = entry.manifest.as_ref().unwrap();
    let cap = m.capabilities.iter().find(|c| c.name == capability).unwrap();
    let mut input = permissions::strip_approval(input);
    let errors = schema::validate(&cap.input_schema, &input);
    if !errors.is_empty() {
        return err(ErrorCode::InvalidInput, errors.join("; "));
    }
    if who.approved {
        input[APPROVED_KEY] = json!(true);
    }
    let (out, info) = sup.invoke_with_stack(entry, capability, &input, None, who.depth, who.stack)?;
    // Tools mark what changed something ("side_effect": true); plans and approvals too.
    if who.approved || out.get("side_effect") == Some(&Value::Bool(true)) || out.get("needs_approval") == Some(&Value::Bool(true)) {
        permissions::audit(cfg, json!({"event": "invoke", "component": info.component, "capability": capability,
                                        "caller": who.component.unwrap_or("user"), "approved": who.approved,
                                        "needs_approval": out.get("needs_approval") == Some(&Value::Bool(true))}));
    }
    // A tool asked to act without approval answers with a plan; the Core keeps it.
    if out.get("needs_approval") == Some(&Value::Bool(true)) && !who.approved {
        let mut clean = input.clone();
        if let Some(o) = clean.as_object_mut() {
            o.remove(APPROVED_KEY);
        }
        let id = permissions::store_pending(cfg, &info.component, capability, &clean, &out["plan"])?;
        sup.emit(json!({"type": "approval.requested", "source": "core",
                        "data": {"id": id, "component": info.component, "capability": capability, "plan": out["plan"]}}));
        return Ok(json!({"component": info.component, "version": info.version, "cold_start": info.cold_start,
                         "latency_ms": (info.latency_ms * 1000.0).round() / 1000.0,
                         "output": {"needs_approval": true, "approval_id": id, "plan": out["plan"],
                                    "note": format!("not done yet: approve with `aurioun approve {id}`")}}));
    }
    let errors = schema::validate(&cap.output_schema, &out);
    if !errors.is_empty() {
        return err(ErrorCode::Internal, format!("output violates schema: {}", errors.join("; ")));
    }
    Ok(json!({"component": info.component, "version": info.version, "cold_start": info.cold_start,
              "latency_ms": (info.latency_ms * 1000.0).round() / 1000.0, "output": out}))
}

/// Runs a capability (component or `core.*`) for (capability, input, calling component,
/// forced provider, depth, component call stack). Provided by the Engine.
pub type Dispatch = dyn Fn(&str, &Value, Option<&str>, Option<&str>, u32, &[String]) -> Result<Value> + Send + Sync;

/// The hook the supervisor uses for ACP `call` lines.
pub fn call_hook(dispatch: Arc<Dispatch>) -> Arc<crate::supervisor::CallHook> {
    Arc::new(move |cap: &str, input: &Value, from: &str, depth: u32, stack: &[String]| {
        dispatch(cap, input, Some(from), None, depth, stack).map(|r| r["output"].clone())
    })
}

// ---- events -------------------------------------------------------------------------------

fn glob(pat: &str, s: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == s;
    }
    let mut rest = s;
    for (i, p) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(p) else { return false };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.ends_with(p);
        } else {
            let Some(at) = rest.find(p) else { return false };
            rest = &rest[at + p.len()..];
        }
    }
    true
}

pub fn rule_matches(rule: &EventRule, ev: &Value) -> bool {
    let on = &rule.on;
    (on.kind.is_empty() || glob(&on.kind, ev["type"].as_str().unwrap_or("")))
        && (on.source.is_empty() || on.source == ev["source"].as_str().unwrap_or(""))
        && on.matches.iter().all(|(k, pat)| {
            let v = &ev["data"][k];
            glob(pat, &v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
        })
}

/// "$data.path" -> the event's data.path (whole string), recursively.
pub fn fill(t: &Value, ev: &Value) -> Value {
    match t {
        Value::String(s) if s.starts_with("$data.") => ev["data"].pointer(&format!("/{}", s[6..].replace('.', "/"))).cloned().unwrap_or(Value::Null),
        Value::String(s) if s == "$event" => ev.clone(),
        Value::String(s) => Value::String(s.replace("$type", ev["type"].as_str().unwrap_or("")).replace("$source", ev["source"].as_str().unwrap_or(""))),
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, ev)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), fill(v, ev))).collect()),
        x => x.clone(),
    }
}

pub type Recent = Arc<Mutex<VecDeque<Value>>>;

/// Consume events: log, keep the last 500, run matching rules (each in its own thread).
/// An `invoke.request` event asks the Core to invoke a capability of the component that
/// sent it (a background thread of a component cannot call the Core directly).
pub fn start_event_bus(cfg: Config, dispatch: Arc<Dispatch>, rx: mpsc::Receiver<Value>, recent: Recent) {
    std::thread::Builder::new()
        .name("aurioun-events".into())
        .spawn(move || {
            let log = cfg.data_dir.join("events.jsonl");
            for mut ev in rx {
                ev["at"] = json!(permissions::now());
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
                    use std::io::Write;
                    let _ = writeln!(f, "{ev}");
                }
                if ev["type"] == "invoke.request" {
                    let (d, ev, cfg_c) = (Arc::clone(&dispatch), ev.clone(), cfg.clone());
                    std::thread::spawn(move || {
                        let source = ev["source"].as_str().unwrap_or("").to_string();
                        let cap = ev["data"]["capability"].as_str().unwrap_or("").to_string();
                        if source.is_empty() || cap.is_empty() || cap.starts_with("core.") {
                            permissions::audit(&cfg_c, json!({"event": "invoke.request.denied", "source": source, "capability": cap}));
                            return;
                        }
                        let _ = d(&cap, &ev["data"]["input"], Some(&source), Some(&source), 0, &[]);
                    });
                    continue;
                }
                {
                    let mut r = recent.lock().unwrap();
                    r.push_back(ev.clone());
                    while r.len() > 500 {
                        r.pop_front();
                    }
                }
                for rule in cfg.events.rules.iter().filter(|r| rule_matches(r, &ev)).cloned() {
                    let (cfg, d, ev) = (cfg.clone(), Arc::clone(&dispatch), ev.clone());
                    std::thread::spawn(move || {
                        let input = fill(&rule.action.input, &ev);
                        let source = ev["source"].as_str().unwrap_or("").to_string();
                        let r = d(&rule.action.capability, &input, Some(&source), None, 0, &[]);
                        permissions::audit(&cfg, json!({"event": "rule", "on": ev["type"], "capability": rule.action.capability,
                                                         "ok": r.is_ok(), "error": r.err().map(|e| e.to_string())}));
                    });
                }
            }
        })
        .expect("spawn event bus");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{EventAction, EventMatch};

    #[test]
    fn globs_and_rules() {
        assert!(glob("*.xlsx", "E:/a/b.xlsx"));
        assert!(glob("fs.*", "fs.changed"));
        assert!(!glob("*.xlsx", "b.csv"));
        assert!(glob("a*c*e", "abcde"));
        let rule = EventRule {
            on: EventMatch { kind: "fs.changed".into(), source: String::new(), matches: [("path".to_string(), "*.xlsx".to_string())].into() },
            action: EventAction { capability: "table.read".into(), input: json!({"path": "$data.path", "note": "$type from $source"}) },
        };
        let ev = json!({"type": "fs.changed", "source": "fs", "data": {"path": "E:/x/y.xlsx"}});
        assert!(rule_matches(&rule, &ev));
        assert!(!rule_matches(&rule, &json!({"type": "fs.changed", "data": {"path": "y.csv"}})));
        assert_eq!(fill(&rule.action.input, &ev), json!({"path": "E:/x/y.xlsx", "note": "fs.changed from fs"}));
    }
}
