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
use crate::planner;
use crate::understand::{self, Intent, Route, Understanding};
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
        // Point `models/active.json` at the configured model when it is downloaded. Cheap
        // (no hashing, no network); a missing catalog only means no language model.
        let _ = crate::models::sync(&cfg);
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

    /// Understand a free-text request, plan it, run it and verify the results. A request
    /// that asks for several things is split into dependent steps (see `planner.rs`).
    pub fn ask(&self, text: &str) -> Value {
        let t0 = Instant::now();
        let clauses = planner::split(understand::strip_quotes(text));
        if clauses.len() < 2 {
            let entries = self.entries();
            let u = self.understand(text, &entries);
            let t_understand = ms(t0);
            return self.answer(text, &u, &entries, t0, t_understand);
        }
        self.ask_plan(text, &clauses, t0)
    }

    /// Rules first, then the `text.intent` Expert when the rules do not decide.
    fn understand(&self, text: &str, entries: &[Entry]) -> Understanding {
        let mut u = understand::understand(text, entries);
        if u.needs_model() {
            if let Some(ranked) = self.model_intent(understand::strip_quotes(text)) {
                u.apply_ranked(&ranked, entries);
            }
        }
        u
    }

    fn answer(&self, text: &str, u: &Understanding, entries: &[Entry], t0: Instant, t_understand: f64) -> Value {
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
                let (s, a, x) = self.delegate(understand::strip_quotes(text), routes, entries);
                (s, a, x)
            }
            Intent::Search { query } => self.search(query, entries),
            Intent::Greeting => ("ok".to_string(), json!({"greeting": greeting(u.language)}), Value::Null),
            Intent::Unknown => {
                let reason = if u.source == "model" { "this request is outside what Aurioun Core One handles" } else { "no built-in skill or installed Expert matches this request" };
                self.generate_fallback(text, u.language, reason)
            }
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

    /// Several requests in one: understand each clause (in parallel), build the dependency
    /// plan, then run it level by level; steps of one level run in parallel.
    fn ask_plan(&self, text: &str, clauses: &[String], t0: Instant) -> Value {
        let entries = self.entries();
        let us: Vec<Understanding> = std::thread::scope(|s| {
            let hs: Vec<_> = clauses.iter().map(|c| s.spawn(|| self.understand(c, &entries))).collect();
            hs.into_iter().map(|h| h.join().expect("understanding thread")).collect()
        });
        let kinds: Vec<&str> = us.iter().map(Understanding::kind).collect();
        let steps = planner::build(clauses, &kinds);
        let t_plan = ms(t0);

        let mut results: Vec<Value> = vec![Value::Null; steps.len()];
        let levels = steps.iter().map(|s| s.level).max().unwrap_or(0);
        for level in 0..=levels {
            let done = &results;
            let wave: Vec<(usize, Value)> = std::thread::scope(|s| {
                let hs: Vec<_> = steps
                    .iter()
                    .filter(|st| st.level == level)
                    .map(|st| {
                        let u = &us[st.index];
                        let entries = &entries;
                        s.spawn(move || (st.index, self.run_step(st, u, done, entries)))
                    })
                    .collect();
                hs.into_iter().map(|h| h.join().expect("step thread")).collect()
            });
            for (i, mut v) in wave {
                v["id"] = json!(format!("s{}", i + 1));
                v["kind"] = json!(steps[i].kind.name());
                v["depends_on"] = json!(steps[i].depends_on.iter().map(|d| format!("s{}", d + 1)).collect::<Vec<_>>());
                results[i] = v;
            }
        }

        let ok = results.iter().filter(|r| r["status"] == "ok").count();
        let status = if ok == results.len() {
            "ok"
        } else if ok > 0 || results.iter().any(|r| matches!(r["status"].as_str(), Some("partial" | "uncertain" | "conflict"))) {
            "partial"
        } else if results.iter().all(|r| r["status"] == "abstained" || r["status"] == "skipped") {
            "abstained"
        } else {
            "error"
        };
        let plan: Vec<Value> = steps
            .iter()
            .map(|s| json!({"step": format!("s{}", s.index + 1), "text": s.text, "kind": s.kind.name(), "intent": kinds[s.index],
                            "depends_on": s.depends_on.iter().map(|d| format!("s{}", d + 1)).collect::<Vec<_>>(), "level": s.level}))
            .collect();
        let language = crate::text::detect_language(understand::strip_quotes(text));
        json!({
            "request": {"text": text},
            "understanding": {"language": language, "intent": {"type": "plan", "steps": steps.len()}, "source": "planner"},
            "status": status,
            "plan": plan,
            "results": results,
            "timing_ms": {"understand_and_plan": t_plan, "total": ms(t0)},
        })
    }

    fn run_step(&self, st: &planner::Step, u: &Understanding, done: &[Value], entries: &[Entry]) -> Value {
        let t0 = Instant::now();
        if st.kind == planner::StepKind::Ask {
            return self.answer(&st.text, u, entries, t0, 0.0);
        }
        let out = json!({"request": {"text": st.text}});
        let finish = |mut out: Value, intent: Value, status: &str, answer: Value, reason: Option<String>| {
            out["understanding"] = json!({"language": u.language, "intent": intent, "source": "planner"});
            out["status"] = json!(status);
            out["answer"] = answer;
            if let Some(r) = reason {
                out["reason"] = json!(r);
            }
            out["timing_ms"] = json!({"total": ms(t0)});
            out
        };
        let Some(&dep) = st.depends_on.first() else {
            return finish(out, json!({"type": st.kind.name()}), "abstained", Value::Null,
                          Some("this refers to an earlier listing, but the request contains none".into()));
        };
        let src = &done[dep];
        if matches!(src["status"].as_str(), Some("error" | "skipped") | None) {
            return finish(out, json!({"type": st.kind.name()}), "skipped", Value::Null, Some(format!("step s{} did not produce a result", dep + 1)));
        }
        // Fields the earlier step found: a listing's merged answer, or what a search wants.
        let fields = if src["answer"]["looking_for"].is_object() { src["answer"]["looking_for"].clone() } else { src["answer"].clone() };
        let field = |name: &str| fields.get(name).filter(|v| v.is_number()).map(|v| v.to_string());
        match st.kind {
            planner::StepKind::RememberFrom => {
                let source_text = done[dep]["request"]["text"].as_str().unwrap_or("").to_string();
                let facts: Vec<String> = fields
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, v)| !v.is_null() && v.as_str() != Some("non_specifie"))
                    .map(|(k, v)| format!("{k}: {}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
                    .collect();
                let note = if facts.is_empty() { source_text } else { format!("{source_text} [{}]", facts.join("; ")) };
                match self.remember_with(&note, "plan") {
                    Ok(rec) => finish(out, json!({"type": "remember", "text": note}), "ok", json!({"remembered": rec}), None),
                    Err(e) => finish(out, json!({"type": "remember", "text": note}), "error", Value::Null, Some(e.message)),
                }
            }
            planner::StepKind::PricePerM2 => match (field("price_in_million"), field("area_m2")) {
                (Some(p), Some(a)) => {
                    let expression = format!("{p} / {a}");
                    match logic::evaluate(&expression) {
                        Ok(v) => finish(out, json!({"type": "calculate", "expression": expression}), "ok",
                                        json!({"expression": expression, "result": v.to_json(), "unit": "million per m²",
                                               // 1 million (مليون) = 10,000 DA
                                               "dzd_per_m2": logic::evaluate(&format!("{p} * 10000 / {a}")).ok().map(|v| v.to_json()),
                                               "inputs": {"price_in_million": fields["price_in_million"], "area_m2": fields["area_m2"]}}), None),
                        Err(e) => finish(out, json!({"type": "calculate", "expression": expression}), "error", Value::Null, Some(e.message)),
                    }
                }
                (p, _) => {
                    let missing = if p.is_none() { "price" } else { "area" };
                    finish(out, json!({"type": "calculate"}), "abstained", Value::Null, Some(format!("step s{} found no {missing}", dep + 1)))
                }
            },
            planner::StepKind::CalculateFrom => match planner::substitute(&st.text, |f| field(f)) {
                Some(Ok(filled)) => match logic::find_expression(&filled) {
                    Some((expression, _)) => match logic::evaluate(&expression) {
                        Ok(v) => finish(out, json!({"type": "calculate", "expression": expression}), "ok", json!({"expression": expression, "result": v.to_json()}), None),
                        Err(e) => finish(out, json!({"type": "calculate", "expression": expression}), "error", Value::Null, Some(e.message)),
                    },
                    None => finish(out, json!({"type": "calculate"}), "abstained", Value::Null, Some("no calculation found".into())),
                },
                Some(Err(f)) => finish(out, json!({"type": "calculate"}), "abstained", Value::Null, Some(format!("step s{} found no {f}", dep + 1))),
                None => finish(out, json!({"type": "calculate"}), "abstained", Value::Null, Some("no field named".into())),
            },
            planner::StepKind::Ask => unreachable!(),
        }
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
    fn model_intent(&self, text: &str) -> Option<Vec<(String, f64)>> {
        let r = self.invoke("text.intent", &json!({"texts": [text]}), None).ok()?;
        let p = r.pointer("/output/predictions/0")?;
        let mut ranked: Vec<(String, f64)> = p["ranked"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| Some((x["intent"].as_str()?.to_string(), x["p"].as_f64()?)))
            .collect();
        if ranked.is_empty() {
            ranked.push((p["intent"].as_str()?.to_string(), p["confidence"].as_f64()?));
        }
        Some(ranked)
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

    /// Nothing understood the request: ask the local language model, if one is installed
    /// and `language_model.fallback` is on. Its answer is marked unverified (no Expert
    /// checked it). Without a model the request is abstained, as before.
    fn generate_fallback(&self, text: &str, language: &str, reason: &str) -> (String, Value, Value) {
        let lm = &self.cfg.language_model;
        let abstain = |extra: Option<String>| {
            let mut x = json!({"reason": reason});
            if let Some(e) = extra {
                x["language_model"] = json!(e);
            }
            ("abstained".to_string(), Value::Null, x)
        };
        if !lm.fallback || lm.model.eq_ignore_ascii_case("none") {
            return abstain(None);
        }
        if registry::providers(&self.entries(), "text.generate").is_empty() {
            return abstain(None);
        }
        let lang = match language {
            "ar" | "mixed" => "Arabic (Algerian Darija is fine)",
            "fr" => "French",
            _ => "the user's language",
        };
        let system = format!(
            "You are the language model inside Aurioun Core One, a local assistant for a real-estate agency in Algeria. \
             Answer briefly and plainly in {lang}. If you do not know, say so; never invent prices, laws or facts."
        );
        let input = json!({"messages": [{"role": "system", "content": system}, {"role": "user", "content": understand::strip_quotes(text)}],
                           "max_tokens": 384, "temperature": 0.3});
        match self.invoke("text.generate", &input, None) {
            Ok(r) => {
                let out = &r["output"];
                (
                    "ok".to_string(),
                    json!({"generated": out["text"], "model": out["model"], "tokens_per_s": out["tokens_per_s"]}),
                    json!({"verified": false, "source": format!("{}@{}", r["component"].as_str().unwrap_or("?"), r["version"].as_str().unwrap_or("?")),
                           "note": "generated by the local language model; no Expert checked this answer"}),
                )
            }
            Err(e) => abstain(Some(format!("{}: {}", e.code.as_str(), e.message))),
        }
    }

    // ---- language models ----------------------------------------------------------------

    /// Catalog, machine, recommendation, configured choice and active model.
    pub fn models(&self) -> Result<Value> {
        crate::models::overview(&self.cfg)
    }

    /// Download and verify a model (`auto` = the recommended one) and its runtime.
    pub fn models_pull(&self, id: &str, log: &mut dyn FnMut(&str)) -> Result<Value> {
        let r = crate::models::pull(&self.cfg, id, log)?;
        self.restart_language_models();
        Ok(r)
    }

    /// Choose the model (`auto`, `none` or a catalog id) in the configuration file.
    pub fn models_use(&self, id: &str) -> Result<Value> {
        let r = crate::models::set_configured(&self.cfg, id)?;
        self.restart_language_models();
        Ok(r)
    }

    pub fn models_remove(&self, id: &str) -> Result<Value> {
        crate::models::remove(&self.cfg, id)
    }

    /// A running language-model component holds the previous model: stop it so the next
    /// call loads the new `active.json`.
    fn restart_language_models(&self) {
        for e in self.entries() {
            if e.manifest.as_ref().is_some_and(|m| m.kind == "language-model") {
                self.supervisor.stop(&e.id);
            }
        }
    }

    pub fn shutdown(&self) {
        self.supervisor.stop_all();
    }
}
