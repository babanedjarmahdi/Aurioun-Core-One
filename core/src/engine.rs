//! The Core engine: ties understanding, planning, execution, verification and memory
//! together, and exposes every administrative operation. The CLI and the management API
//! are thin layers over this type, so a GUI built on the API can do anything the CLI can.

use crate::config::Config;
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::logic;
use crate::memory::{FileMemory, MemoryProvider};
use crate::orchestrator;
use crate::registry::{self, Entry};
use crate::schema;
use crate::supervisor::Supervisor;
use crate::understand::{self, Intent, Route};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::Instant;

pub struct Engine {
    pub cfg: Config,
    pub supervisor: Arc<Supervisor>,
    entries: RwLock<Vec<Entry>>,
    memory: Box<dyn MemoryProvider>,
    started: Instant,
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0
}

fn fill_template(t: &Value, text: &str) -> Value {
    match t {
        Value::String(s) if s == "$TEXT" => Value::String(text.to_string()),
        Value::String(s) => Value::String(s.replace("$TEXT", text)),
        Value::Array(a) => Value::Array(a.iter().map(|v| fill_template(v, text)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), fill_template(v, text))).collect()),
        other => other.clone(),
    }
}

fn greeting(language: &str) -> &'static str {
    match language {
        "ar" | "mixed" => "مرحبا! كيفاش نقدر نعاونك؟ نقدر نحلل إعلان عقار، نحسب، ولا نسجل ونفكرك بالملاحظات.",
        "fr" => "Bonjour ! Je peux analyser une annonce immobilière, faire un calcul, ou noter et retrouver vos notes.",
        _ => "Hello! I can analyse a property listing, do a calculation, or save and recall your notes.",
    }
}

impl Engine {
    pub fn new(cfg: Config) -> Result<Engine> {
        let entries = registry::scan(&cfg)?;
        let memory = Box::new(FileMemory::new(cfg.data_dir.join("memory.jsonl")));
        Ok(Engine { supervisor: Supervisor::new(cfg.clone()), cfg, entries: RwLock::new(entries), memory, started: Instant::now() })
    }

    /// Re-read the registry from disk (after any administrative change).
    pub fn refresh(&self) -> Result<()> {
        let fresh = registry::scan(&self.cfg)?;
        *self.entries.write().unwrap() = fresh;
        Ok(())
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.entries.read().unwrap().clone()
    }

    fn entry(&self, id: &str) -> Result<Entry> {
        self.entries
            .read()
            .unwrap()
            .iter()
            .find(|e| e.id == id)
            .cloned()
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, format!("component '{id}' is not installed")))
    }

    // ---- requests ---------------------------------------------------------------------

    /// Understand a free-text request, plan it, run it and verify the results.
    pub fn ask(&self, text: &str) -> Value {
        let t0 = Instant::now();
        let entries = self.entries();
        let mut u = understand::understand(text, &entries);
        if u.needs_model() {
            if let Some((label, confidence)) = self.model_intent(understand::strip_quotes(text)) {
                u.apply_model(&label, confidence, &entries);
            }
        }
        let t_understand = ms(t0);
        let mut out = json!({"request": {"text": text}, "understanding": u.to_json()});
        let (status, answer, extra) = match &u.intent {
            Intent::Calculate { expression } => match logic::evaluate(expression) {
                Ok(v) => ("ok".to_string(), json!({"expression": expression, "result": v.to_json()}), Value::Null),
                Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
            },
            Intent::Remember { text } => match self.remember_with(text, "ask") {
                Ok(rec) => ("ok".to_string(), json!({"remembered": rec}), Value::Null),
                Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
            },
            Intent::Recall { query } => match self.search_memory(query, 5) {
                Ok(hits) if hits.is_empty() => ("abstained".to_string(), Value::Null, json!({"reason": "nothing in memory matches"})),
                Ok(hits) => ("ok".to_string(), json!({"memories": hits}), Value::Null),
                Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
            },
            Intent::Capabilities => ("ok".to_string(), self.capabilities(), Value::Null),
            Intent::Delegate { routes } => {
                let (s, a, x) = self.delegate(text, routes, &entries);
                (s, a, x)
            }
            Intent::Search { query } => self.search(query, &entries),
            Intent::Greeting => ("ok".to_string(), json!({"greeting": greeting(u.language)}), Value::Null),
            Intent::Unknown => (
                "abstained".to_string(),
                Value::Null,
                json!({"reason": if u.source == "model" { "this request is outside what Aurioun Core One handles" } else { "no built-in skill or installed Expert matches this request" }}),
            ),
        };
        out["status"] = json!(status);
        out["answer"] = answer;
        if let (Some(o), Some(x)) = (out.as_object_mut(), extra.as_object()) {
            for (k, v) in x {
                o.insert(k.clone(), v.clone());
            }
        }
        out["timing_ms"] = json!({"understand": t_understand, "total": ms(t0)});
        out
    }

    /// Run every routed capability in parallel, verify outputs, reconcile.
    fn delegate(&self, text: &str, routes: &[Route], entries: &[Entry]) -> (String, Value, Value) {
        let results: Vec<Value> = std::thread::scope(|s| {
            let handles: Vec<_> = routes
                .iter()
                .map(|r| s.spawn(move || self.run_route(text, r, entries)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| json!({"ok": false, "error": {"code": "INTERNAL", "message": "worker panicked"}}))).collect()
        });
        let answers: Vec<orchestrator::Answer> = results
            .iter()
            .filter(|r| r["ok"] == json!(true))
            .map(|r| orchestrator::flatten(r["component"].as_str().unwrap_or("?"), &r["answer"], self.cfg.min_confidence))
            .collect();
        let (mut status, merged, report) = orchestrator::reconcile(&answers);
        let failed = results.iter().filter(|r| r["ok"] != json!(true)).count();
        if failed > 0 && !answers.is_empty() && status == "ok" {
            status = "partial".to_string(); // some Experts answered, others failed
        }
        let plan: Vec<Value> = routes
            .iter()
            .map(|r| json!({"step": format!("{}:{}", r.component, r.capability), "depends_on": [], "parallel": true}))
            .collect();
        (status, merged, json!({"plan": plan, "steps": results, "reconciliation": report}))
    }

    fn run_route(&self, text: &str, r: &Route, entries: &[Entry]) -> Value {
        let base = json!({"component": r.component, "capability": r.capability});
        let fail = |e: CoreError| {
            let mut b = base.clone();
            b["ok"] = json!(false);
            b["error"] = e.to_json();
            b
        };
        let Some(entry) = entries.iter().find(|e| e.id == r.component) else {
            return fail(CoreError::new(ErrorCode::NotFound, "component vanished"));
        };
        let cap = entry.manifest.as_ref().and_then(|m| m.capabilities.iter().find(|c| c.name == r.capability)).cloned();
        let Some(cap) = cap else { return fail(CoreError::new(ErrorCode::UnknownCapability, "capability vanished")) };
        let Some(routing) = &cap.routing else { return fail(CoreError::new(ErrorCode::Internal, "no routing")) };
        let input = fill_template(&routing.input_template, text);
        let in_errors = schema::validate(&cap.input_schema, &input);
        if !in_errors.is_empty() {
            return fail(CoreError::new(ErrorCode::InvalidInput, in_errors.join("; ")));
        }
        match self.supervisor.invoke(entry, &cap.name, &input, None) {
            Err(e) => fail(e),
            Ok((output, info)) => {
                let out_errors = schema::validate(&cap.output_schema, &output);
                if !out_errors.is_empty() {
                    return fail(CoreError::new(ErrorCode::Internal, format!("output violates schema: {}", out_errors.join("; "))));
                }
                let answer = if routing.output_path.is_empty() { Some(&output) } else { output.pointer(&routing.output_path) };
                let Some(answer) = answer.cloned() else {
                    return fail(CoreError::new(ErrorCode::Internal, format!("output has nothing at {}", routing.output_path)));
                };
                let mut b = base.clone();
                b["ok"] = json!(true);
                b["version"] = json!(info.version);
                b["cold_start"] = json!(info.cold_start);
                b["latency_ms"] = json!((info.latency_ms * 1000.0).round() / 1000.0);
                b["answer"] = answer;
                b
            }
        }
    }

    /// Call one capability directly with structured input (input and output are validated).
    pub fn invoke(&self, capability: &str, input: &Value, component: Option<&str>) -> Result<Value> {
        let entries = self.entries();
        let mut providers = registry::providers(&entries, capability);
        if let Some(c) = component {
            providers.retain(|e| e.id == c);
        }
        let Some(entry) = providers.first() else {
            return err(ErrorCode::UnknownCapability, format!("no usable component offers '{capability}'"));
        };
        let cap = entry.manifest.as_ref().unwrap().capabilities.iter().find(|c| c.name == capability).unwrap();
        let errors = schema::validate(&cap.input_schema, input);
        if !errors.is_empty() {
            return err(ErrorCode::InvalidInput, errors.join("; "));
        }
        let (out, info) = self.supervisor.invoke(entry, capability, input, None)?;
        let errors = schema::validate(&cap.output_schema, &out);
        if !errors.is_empty() {
            return err(ErrorCode::Internal, format!("output violates schema: {}", errors.join("; ")));
        }
        Ok(json!({"component": info.component, "version": info.version, "cold_start": info.cold_start,
                  "latency_ms": (info.latency_ms * 1000.0).round() / 1000.0, "output": out}))
    }

    pub fn capabilities(&self) -> Value {
        let mut caps = vec![
            json!({"capability": "core.calculate", "provider": "core", "description": "Arithmetic and comparisons"}),
            json!({"capability": "core.memory", "provider": "core", "description": "Remember and recall notes"}),
        ];
        for e in self.entries().iter().filter(|e| e.usable()) {
            for c in &e.manifest.as_ref().unwrap().capabilities {
                caps.push(json!({"capability": c.name, "provider": e.id, "version": e.active, "description": c.description}));
            }
        }
        json!({"capabilities": caps})
    }

    pub fn remember(&self, text: &str) -> Result<Value> {
        self.remember_with(text, "api")
    }

    pub fn recall(&self, query: &str, k: usize) -> Result<Value> {
        Ok(json!({"memories": self.search_memory(query, k)?}))
    }

    // ---- learned understanding (optional text-encoder Expert) --------------------------

    /// `text.intent` prediction, or None when no encoder is installed or it fails (the
    /// Core then keeps its rule and keyword understanding).
    fn model_intent(&self, text: &str) -> Option<(String, f64)> {
        let r = self.invoke("text.intent", &json!({"texts": [text]}), None).ok()?;
        let p = r.pointer("/output/predictions/0")?;
        Some((p["intent"].as_str()?.to_string(), p["confidence"].as_f64()?))
    }

    /// Sentence embedding for semantic memory, or None without an encoder.
    fn embed(&self, text: &str) -> Option<Vec<f32>> {
        let r = self.invoke("text.embed", &json!({"texts": [text]}), None).ok()?;
        let v: Vec<f32> = r.pointer("/output/embeddings/0")?.as_array()?.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
        (!v.is_empty()).then_some(v)
    }

    fn remember_with(&self, text: &str, source: &str) -> Result<Value> {
        let vec = self.embed(text.trim());
        self.memory.add(text, source, vec.as_deref())
    }

    fn search_memory(&self, query: &str, k: usize) -> Result<Vec<Value>> {
        let vec = self.embed(query);
        self.memory.search(query, k, vec.as_deref())
    }

    /// A property search: read what the person wants with the listing Experts, and look
    /// for related notes (matching by meaning, across languages) in memory.
    fn search(&self, query: &str, entries: &[Entry]) -> (String, Value, Value) {
        let routes = understand::all_routes(entries);
        let (status, criteria, extra) = if routes.is_empty() {
            ("ok".to_string(), Value::Null, json!({}))
        } else {
            self.delegate(query, &routes, entries)
        };
        let notes = self.search_memory(query, 5).unwrap_or_default();
        let status = if criteria.is_null() && notes.is_empty() { "abstained".to_string() } else { status };
        let mut extra = extra;
        if status == "abstained" {
            extra["reason"] = json!("no listing Expert is installed and nothing in memory matches");
        }
        (status, json!({"looking_for": criteria, "matching_notes": notes}), extra)
    }

    // ---- administration ---------------------------------------------------------------

    pub fn components(&self) -> Value {
        json!({"components": self.entries().iter().map(Entry::to_json).collect::<Vec<_>>()})
    }

    pub fn component(&self, id: &str) -> Result<Value> {
        let e = self.entry(id)?;
        let mut v = e.to_json();
        v["manifest"] = serde_json::to_value(&e.manifest)?;
        Ok(v)
    }

    fn after_change(&self, id: &str, r: Value) -> Result<Value> {
        self.supervisor.stop(id); // the next call starts whatever is now active
        self.refresh()?;
        Ok(r)
    }

    pub fn install(&self, src: &Path, activate: bool) -> Result<Value> {
        let r = registry::install(&self.cfg, src, activate)?;
        let id = crate::manifest::load(src)?.id;
        self.after_change(&id, r)
    }

    pub fn activate(&self, id: &str, version: &str) -> Result<Value> {
        let r = registry::activate(&self.cfg, id, version)?;
        self.after_change(id, r)
    }

    pub fn rollback(&self, id: &str) -> Result<Value> {
        let r = registry::rollback(&self.cfg, id)?;
        self.after_change(id, r)
    }

    pub fn remove(&self, id: &str, version: &str) -> Result<Value> {
        let r = registry::remove(&self.cfg, id, version)?;
        self.refresh()?;
        Ok(r)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<Value> {
        let r = registry::set_enabled(&self.cfg, id, enabled)?;
        self.after_change(id, r)
    }

    pub fn load(&self, id: &str) -> Result<Value> {
        let e = self.entry(id)?;
        if !e.usable() {
            return err(ErrorCode::NotReady, format!("'{id}' is not usable: {}", e.problems.join("; ")));
        }
        self.supervisor.preload(&e)
    }

    pub fn unload(&self, id: &str) -> Result<Value> {
        self.entry(id)?;
        Ok(json!({"id": id, "stopped": self.supervisor.stop(id)}))
    }

    /// Start every usable component, check `hello` identity and `health`, stop it again
    /// if it was not running before.
    pub fn diagnose(&self) -> Value {
        let mut out = Vec::new();
        for e in self.entries() {
            let mut d = json!({"id": e.id, "active": e.active, "enabled": e.enabled, "problems": e.problems});
            if e.usable() {
                let t0 = Instant::now();
                match self.supervisor.preload(&e) {
                    Ok(r) => {
                        d["start_and_load_ms"] = json!(ms(t0));
                        d["load"] = r;
                        d["healthy"] = json!(true);
                    }
                    Err(er) => {
                        d["healthy"] = json!(false);
                        d["error"] = er.to_json();
                    }
                }
                self.supervisor.stop(&e.id);
            } else {
                d["healthy"] = json!(false);
            }
            out.push(d);
        }
        json!({"components": out, "hardware": crate::hw::report()})
    }

    pub fn status(&self) -> Value {
        json!({
            "core_version": crate::CORE_VERSION,
            "protocol": crate::PROTOCOL_VERSION,
            "uptime_s": self.started.elapsed().as_secs(),
            "hardware": crate::hw::report(),
            "runtime": self.supervisor.status(),
            "memory_provider": self.memory.describe(),
        })
    }

    pub fn config_json(&self) -> Value {
        serde_json::to_value(&self.cfg).unwrap_or(Value::Null)
    }

    pub fn shutdown(&self) {
        self.supervisor.stop_all();
    }
}
