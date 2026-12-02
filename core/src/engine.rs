//! The Core engine: ties understanding, planning, execution, verification and memory
//! together, and exposes every administrative operation. The CLI and the management API
//! are thin layers over this type, so a GUI built on the API can do anything the CLI can.

use crate::config::Config;
use crate::conversation::{self, Conversations, Turn};
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::logic;
use crate::memory::{FileMemory, MemoryFilter, MemoryProvider, MemoryScope};
use crate::orchestrator;
use crate::registry::{self, Entry};
use crate::supervisor::Supervisor;
use crate::planner;
use crate::router;
use crate::understand::{self, Intent, Route, Understanding};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

pub struct Engine {
    pub cfg: Config,
    pub supervisor: Arc<Supervisor>,
    entries: Arc<RwLock<Vec<Entry>>>,
    /// The last 500 events emitted by components.
    recent_events: crate::runtime::Recent,
    /// Taken by `attach`, which starts the event bus.
    event_rx: Mutex<Option<std::sync::mpsc::Receiver<Value>>>,
    memory: Box<dyn MemoryProvider>,
    /// Conversation turns kept between requests (`data/conversations`).
    pub conversations: Conversations,
    started: Instant,
    /// Routing-by-meaning index of the installed capabilities' examples (built on first
    /// use, cached in `data/routing-index.json`, rebuilt when components change).
    semantic: Mutex<Option<Arc<router::Index>>>,
}

/// Turns of the conversation given to the language model, newest last.
const HISTORY_TURNS: usize = 12;
/// Characters of conversation given to the language model (a small local context).
const HISTORY_CHARS: usize = 4_000;

/// A file the user attached to a request. It is written under `data/files/uploads` so an
/// Expert can read it as a file (the console sends its bytes inline).
#[derive(Debug, Clone)]
pub struct Attachment {
    pub path: std::path::PathBuf,
    pub name: String,
}

/// A file as the API/console sent it, before it is written on disk.
#[derive(Debug, Clone)]
pub struct AttachmentInput {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The Desktop folder this user actually sees (OneDrive redirects it on many machines).
fn desktop_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from)?;
    let redirected = home.join("OneDrive").join("Desktop");
    if redirected.is_dir() {
        return Some(redirected);
    }
    let plain = home.join("Desktop");
    plain.is_dir().then_some(plain)
}

/// One harmless file name (no separators, no traversal, no control characters).
fn safe_file_name(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control())
        .take(100)
        .collect();
    s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() {
        s = "attachment".into();
    }
    // A Windows device name (CON, NUL, COM1 …) is the device even inside a directory and with
    // an extension, so `CON.txt` would block on console input. Never let a caller pick one.
    if core_is_reserved_name(&s) {
        s = format!("_{s}");
    }
    s
}

/// True for the Win32 device names, compared on the stem before the first dot.
fn core_is_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches([' ', '.']).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
}

/// The extension to give an attachment the console did not name.
fn attachment_ext(text: &str) -> &'static str {
    let head = text.trim_start();
    if head.starts_with("<?xml") || head.starts_with("<kml") {
        return if text.contains("<Placemark") { "kml" } else { "xml" };
    }
    if head.starts_with('{') || head.starts_with('[') {
        return "json";
    }
    let first = text.lines().next().unwrap_or("");
    if first.matches('\t').count() >= 1 {
        return "tsv";
    }
    if first.matches(',').count() >= 1 || first.matches(';').count() >= 2 {
        return "csv";
    }
    "txt"
}


/// Characters of conversation plus request given to the local model in one fallback turn.
/// The installed models hold a 4,096-token context and Arabic runs at roughly two
/// characters per token, so 6,000 characters leave room for the system prompt and the
/// answer. Without this, a pasted 25 KB file was refused with "exceeds the available
/// context size" instead of being read as far as it fits.
const FALLBACK_PROMPT_CHARS: usize = 6_000;
/// Space always kept for the request itself, even when the conversation is long.
const FALLBACK_MIN_ASKED_CHARS: usize = 1_500;

/// The newest turns that fit in `total - min_asked` characters (oldest first), and how many
/// characters are left for the request.
fn fit_history<'a>(history: &'a [Turn], total: usize, min_asked: usize) -> (Vec<&'a Turn>, usize) {
    let mut used = 0usize;
    let mut kept = Vec::new();
    for t in history.iter().rev() {
        let n = t.text.chars().count();
        if used + n > total.saturating_sub(min_asked) {
            break;
        }
        used += n;
        kept.push(t);
    }
    kept.reverse();
    (kept, total - used)
}

/// `text` cut to at most `max` characters, on a character boundary, marked with `…`.
fn fit_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The text that decides routing: what the user asked, never the attachment they sent.
/// With no request of its own (the console allows a bare file), the attachment is all the
/// user gave and is routed on.
fn routing_text<'a>(request: &'a str, combined: &'a str) -> &'a str {
    if request.trim().is_empty() {
        combined
    } else {
        request.trim()
    }
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0
}

fn fill_template(t: &Value, text: &str, attachments: &[Attachment]) -> Value {
    match t {
        Value::String(s) if s == "$TEXT" => Value::String(text.to_string()),
        // A whole value: the list of files, usable as a JSON array in an input template.
        Value::String(s) if s == "$ATTACHMENTS" => Value::Array(
            attachments.iter().map(|a| json!({"path": a.path.display().to_string(), "name": a.name})).collect(),
        ),
        Value::String(s) if s == "$ATTACHMENT_PATHS" => {
            Value::Array(attachments.iter().map(|a| json!(a.path.display().to_string())).collect())
        }
        Value::String(s) if s == "$ATTACHMENT_NAMES" => Value::Array(attachments.iter().map(|a| json!(a.name)).collect()),
        Value::String(s) => {
            let mut out = s.replace("$TEXT", text);
            if let Some(a) = attachments.first() {
                // Longest name first: `$ATTACHMENT_NAME` contains `$ATTACHMENT`.
                out = out.replace("$ATTACHMENT_NAME", &a.name).replace("$ATTACHMENT", &a.path.display().to_string());
            }
            if let Some(d) = desktop_dir() {
                out = out.replace("$DESKTOP", &d.display().to_string());
            }
            Value::String(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| fill_template(v, text, attachments)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), fill_template(v, text, attachments))).collect()),
        other => other.clone(),
    }
}

/// Replace whole identifiers in `expr` with numeric field values from `fields` without
/// corrupting prefix-sharing names (e.g. `price` vs `price_per_m2`).
pub(crate) fn substitute_derived(expr: &str, fields: &Value) -> std::result::Result<(String, serde_json::Map<String, Value>), String> {
    let mut out = String::with_capacity(expr.len());
    let mut inputs = serde_json::Map::new();
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_alphabetic() || chars[i] == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            let Some(val) = fields.get(&ident).filter(|v| v.is_number()) else {
                return Err(ident);
            };
            inputs.insert(ident, val.clone());
            out.push_str(&val.to_string());
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Ok((out, inputs))
}

/// The fields an earlier step produced, and the placeholder values its component declares as
/// "unspecified". Both come from the producing component's manifest: `fields_pointer` names
/// the fields map inside its answer, and `empty_markers` the strings that mean "no value".
/// Without a pointer — or when the pointer finds no object — the answer itself is the fields map.
fn step_fields_and_markers(src: &Value, entries: &[Entry]) -> (Value, Vec<String>) {
    let comp = src["component"]
        .as_str()
        .or_else(|| src.pointer("/understanding/intent/component").and_then(Value::as_str))
        .or_else(|| src["source"].as_str().and_then(|s| s.split('@').next()));
    let manifest = comp.and_then(|id| entries.iter().find(|e| e.id == id).and_then(|e| e.manifest.as_ref()));
    let markers = manifest.map(|m| m.empty_markers.clone()).unwrap_or_default();
    let ptr = manifest.map(|m| m.fields_pointer.trim()).unwrap_or("");
    let answer = &src["answer"];
    let fields = if ptr.is_empty() {
        answer.clone()
    } else {
        let ptr = if ptr.starts_with('/') { ptr.to_string() } else { format!("/{ptr}") };
        answer.pointer(&ptr).filter(|v| v.is_object()).cloned().unwrap_or_else(|| answer.clone())
    };
    (fields, markers)
}

fn greeting(language: &str) -> &'static str {
    match language {
        "ar" | "mixed" => "مرحبا! كيفاش نقدر نعاونك؟ اكتب help باش تشوف واش نقدر ندير.",
        "fr" => "Bonjour ! Comment puis-je vous aider ? Tapez help pour voir ce que je sais faire.",
        _ => "Hello! How can I help? Type help to see what I can do.",
    }
}

impl Engine {
    pub fn new(cfg: Config) -> Result<Engine> {
        let entries = registry::scan(&cfg)?;
        let memory_path = if cfg.edition == "universal" {
            cfg.data_dir.join("memory.jsonl")
        } else {
            cfg.data_dir.join("editions").join(&cfg.edition).join("memory.jsonl")
        };
        let memory = Box::new(FileMemory::for_edition(memory_path, &cfg.edition));
        // Point `models/active.json` at the configured model when it is downloaded. Cheap
        // (no hashing, no network); a missing catalog only means no language model.
        let _ = crate::models::sync(&cfg);
        let entries = Arc::new(RwLock::new(entries));
        let supervisor = Supervisor::new(cfg.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        supervisor.set_event_sink(tx);
        let conversations = Conversations::new(&cfg.data_dir);
        Ok(Engine { supervisor, cfg, entries, recent_events: Arc::default(), event_rx: Mutex::new(Some(rx)), memory, conversations, started: Instant::now(), semantic: Mutex::new(None) })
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
        self.ask_ctx(text, 0, &[])
    }

    /// A request that carries an attachment (the web console sends the file inline).
    ///
    /// The attachment is part of what is answered over, but it never decides *which*
    /// Expert answers: routing — including an Expert that declares `exclusive` routing and
    /// takes the request whole — is judged on what the user asked. Before this split,
    /// 25 KB of KML matched the order-list pattern of the commerce Expert and the whole
    /// request was handed to it, which then timed out.
    ///
    /// With a `conversation` id the previous turns of that conversation are read first and
    /// the new turn is stored afterwards.
    pub fn ask_full(&self, request: &str, attachment: &str, conversation_id: Option<&str>, attachment_name: Option<&str>) -> Value {
        let files = if attachment.trim().is_empty() {
            Vec::new()
        } else {
            let name = attachment_name
                .map(safe_file_name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("attachment.{}", attachment_ext(attachment)));
            vec![AttachmentInput { name, bytes: attachment.as_bytes().to_vec() }]
        };
        self.ask_with_attachments(request, &files, conversation_id)
    }

    /// A request that carries one or more files (the console sends their bytes inline,
    /// base64 for binary files). Every file is written under `data/files/uploads` and an
    /// Expert reads it with its own fs grant; the request alone decides the route.
    pub fn ask_with_attachments(&self, request: &str, files: &[AttachmentInput], conversation_id: Option<&str>) -> Value {
        let saved = self.save_attachments(files);
        let combined = if saved.is_empty() { request.to_string() } else { self.combine_with_files(request, &saved) };
        let asked = if request.trim().is_empty() { combined.clone() } else { request.to_string() };
        let routing = routing_text(&asked, &combined).to_string();
        let Some(id) = conversation_id.and_then(conversation::clean_id) else {
            return self.ask_routed(&combined, &routing, &[], &saved, 0, &[]);
        };
        let history = self.conversations.recent(&id, HISTORY_TURNS, HISTORY_CHARS);
        let mut out = self.ask_routed(&combined, &routing, &history, &saved, 0, &[]);
        let said = if request.trim().is_empty() { combined.as_str() } else { request };
        let _ = self.conversations.append(&id, "user", said);
        let _ = self.conversations.append(&id, "core", &crate::openai::render(&out));
        out["conversation"] = json!({"id": id, "context_turns": history.len(), "stored_turns": history.len() + 2});
        out
    }

    /// The request plus a short, bounded view of the files for the language-model fallback
    /// and for `request.text`. Text files are included (up to 16 000 characters in total);
    /// binary files contribute only their name and size.
    fn combine_with_files(&self, request: &str, saved: &[Attachment]) -> String {
        let mut out = request.trim().to_string();
        let mut budget = 16_000usize;
        for a in saved {
            let ext = a.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let text = matches!(ext.as_str(), "txt" | "md" | "csv" | "tsv" | "json" | "jsonl" | "kml" | "xml" | "html" | "htm" | "log")
                .then(|| std::fs::read_to_string(&a.path).ok().filter(|t| !t.contains('\0')))
                .flatten();
            match text {
                Some(t) => {
                    let take: String = t.chars().take(budget).collect();
                    if !out.is_empty() {
                        out.push_str("\n\n");
                    }
                    out.push_str(&format!("[file: {}]\n{}", a.name, take));
                    budget = budget.saturating_sub(take.chars().count());
                }
                None => {
                    let n = std::fs::metadata(&a.path).map(|m| m.len()).unwrap_or(0);
                    if !out.is_empty() {
                        out.push_str("\n\n");
                    }
                    out.push_str(&format!("[file: {} ({} bytes, binary)]", a.name, n));
                }
            }
            if budget == 0 {
                out.push_str("\n\n[more files attached]");
                break;
            }
        }
        out
    }

    /// Write every attachment under `data/files/uploads`; returns what was written.
    fn save_attachments(&self, files: &[AttachmentInput]) -> Vec<Attachment> {
        if files.is_empty() {
            return Vec::new();
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        // One folder per request: each file keeps its own name, so an Expert sees
        // `.../uploads/<stamp>/listings.csv` and not a timestamped file name.
        // `create_dir`, not `create_dir_all`: it fails when the directory already exists, so two
        // requests in the same millisecond cannot share a folder and read each other's bytes.
        let base = self.cfg.data_dir.join("files").join("uploads");
        let mut stamp: u128 = stamp;
        let dir = loop {
            let d = base.join(stamp.to_string());
            match std::fs::create_dir(&d) {
                Ok(()) => break d,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && stamp < u128::MAX => stamp += 1,
                Err(_) => return Vec::new(),
            }
        };
        let mut out = Vec::new();
        for f in files.iter().take(32) {
            let mut name = safe_file_name(&f.name);
            if std::path::Path::new(&name).extension().is_none() {
                let ext = match std::str::from_utf8(&f.bytes) {
                    Ok(t) => attachment_ext(t),
                    Err(_) => "bin",
                };
                name = format!("{name}.{ext}");
            }
            let mut path = dir.join(&name);
            // Two attachments with the same name: keep both.
            let mut n = 2;
            while path.exists() {
                let stem = std::path::Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| name.clone());
                let ext = std::path::Path::new(&name).extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
                path = dir.join(if ext.is_empty() { format!("{stem}-{n}") } else { format!("{stem}-{n}.{ext}") });
                n += 1;
            }
            if std::fs::write(&path, &f.bytes).is_ok() {
                out.push(Attachment { path, name });
            }
        }
        out
    }

    /// Answer `text` with `history` as context, without keeping anything on disk (the
    /// OpenAI-compatible endpoint carries the messages per request).
    pub fn ask_with_history(&self, text: &str, history: &[Turn]) -> Value {
        self.ask_routed(text, text, history, &[], 0, &[])
    }

    pub(crate) fn ask_ctx(&self, text: &str, depth: u32, stack: &[String]) -> Value {
        self.ask_routed(text, text, &[], &[], depth, stack)
    }

    fn ask_routed(&self, text: &str, routing: &str, history: &[Turn], attachments: &[Attachment], depth: u32, stack: &[String]) -> Value {
        let t0 = Instant::now();
        let entries = self.entries();
        let norm = crate::text::normalize(understand::strip_quotes(routing));
        // A request an Expert takes whole (exclusive routing) is never split by the planner.
        let whole = understand::exclusive_route(&norm, &entries).is_some();
        let vocab = planner::Vocab::from_entries(&entries);
        // With an attachment, `text` is the request plus the file and `routing` is the request
        // alone. Splitting the combined text would let file content become its own clause and
        // choose the Expert (a "remember …" line in a CSV became a memory write); so an
        // attached request is never planned.
        let clauses = if whole || text != routing { vec![text.to_string()] } else { planner::split_with(understand::strip_quotes(text), &vocab) };
        if clauses.len() < 2 {
            let u = self.understand_ctx(text, routing, &entries, depth, stack);
            let t_understand = ms(t0);
            return self.answer_ctx(text, &u, &entries, t0, t_understand, history, attachments, depth, stack);
        }
        self.ask_plan_ctx(text, &clauses, t0, history, attachments, depth, stack)
    }

    /// Rules first, then the `text.intent` Expert when the rules do not decide.
    fn understand_ctx(&self, text: &str, routing: &str, entries: &[Entry], depth: u32, stack: &[String]) -> Understanding {
        let mut u = understand::understand_routed(text, routing, entries);
        // Learned layers see what the user asked, never the attachment's bytes.
        let asked = if text == routing { text } else { routing };
        if u.needs_model(entries) {
            if let Some((ranked, embedding)) = self.model_intent_ctx(understand::strip_quotes(asked), depth, stack) {
                u.apply_ranked(&ranked, entries);
                if let Some(ix) = embedding.and_then(|e| self.semantic_index_ctx(entries, depth, stack).map(|ix| ix.score(&e))) {
                    u.apply_semantic(&ix, entries);
                }
            }
        } else if matches!(u.intent, understand::Intent::Instruct) && router::has_examples_only(entries) {
            // "قم بتفريغ الملف…" is read as a general instruction by the prefix rules.
            // A capability declared by examples alone (which the intent model cannot know)
            // gets the encoder's embedding instead; without a close match the instruction
            // stays with the language model.
            if let Some(embedding) = self.embed_ctx(understand::strip_quotes(asked), depth, stack) {
                if let Some(ix) = self.semantic_index_ctx(entries, depth, stack) {
                    u.apply_semantic(&ix.score(&embedding), entries);
                }
            }
        }
        u
    }

    /// The routing-by-meaning index for the installed components, or None without an
    /// encoder or without capabilities that declare examples.
    fn semantic_index_ctx(&self, entries: &[Entry], depth: u32, stack: &[String]) -> Option<Arc<router::Index>> {
        let caps = router::routable(entries);
        if caps.is_empty() {
            return None;
        }
        let encoder = registry::providers(entries, "text.embed").first().map(|e| format!("{}@{}", e.id, e.active.clone().unwrap_or_default()))?;
        let fp = router::fingerprint(&caps, &encoder);
        let mut slot = self.semantic.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ix) = slot.as_ref().filter(|ix| ix.fingerprint == fp) {
            return Some(Arc::clone(ix));
        }
        let path = self.cfg.data_dir.join("routing-index.json");
        let cached = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| router::Index::from_json(&v));
        let ix = match cached.filter(|ix| ix.fingerprint == fp) {
            Some(ix) => ix,
            None => {
                let mut out = Vec::new();
                for (component, _, capability, examples) in caps {
                    let mut vectors = Vec::new();
                    for chunk in examples.chunks(64) {
                        let r = self.invoke_ctx("text.embed", &json!({"texts": chunk}), None, depth, stack).ok()?;
                        for e in r.pointer("/output/embeddings")?.as_array()? {
                            vectors.push(e.as_array()?.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect());
                        }
                    }
                    out.push(router::Cap { component, capability, vectors });
                }
                let ix = router::Index { fingerprint: fp, caps: out };
                let _ = std::fs::create_dir_all(&self.cfg.data_dir).and_then(|_| std::fs::write(&path, ix.to_json().to_string()));
                ix
            }
        };
        let ix = Arc::new(ix);
        *slot = Some(Arc::clone(&ix));
        Some(ix)
    }

    fn answer_ctx(&self, text: &str, u: &Understanding, entries: &[Entry], t0: Instant, t_understand: f64, history: &[Turn], attachments: &[Attachment], depth: u32, stack: &[String]) -> Value {
        let mut out = json!({"request": {"text": text}, "understanding": u.to_json()});
        let (status, answer, extra) = match &u.intent {
            Intent::Calculate { expression } => match logic::evaluate(expression) {
                Ok(v) => ("ok".to_string(), json!({"expression": expression, "result": v.to_json()}), Value::Null),
                Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
            },
            Intent::Remember { text } => match self.remember_with_ctx(text, "ask", depth, stack) {
                Ok(rec) => ("ok".to_string(), json!({"remembered": rec}), Value::Null),
                Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
            },
            Intent::Recall { query } => match self.search_memory_ctx(query, 5, depth, stack) {
                Ok(hits) if hits.is_empty() => ("abstained".to_string(), Value::Null, json!({"reason": "nothing in memory matches"})),
                Ok(hits) => ("ok".to_string(), json!({"memories": hits}), Value::Null),
                Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
            },
            Intent::Capabilities => ("ok".to_string(), self.capabilities(), Value::Null),
            Intent::Delegate { routes } => {
                let (s, a, x) = self.delegate_ctx(understand::strip_quotes(text), routes, entries, attachments, depth, stack);
                // Reached by meaning, and every Expert declined: answer as decided before
                // routing by meaning (a capability's examples can be close to a request it
                // cannot serve; the Expert knows better).
                let steps = x["steps"].as_array().cloned().unwrap_or_default();
                let all_declined = !steps.is_empty() && steps.iter().all(|s| s["ok"] == json!(true) && s["answer"]["abstain"] == json!(true));
                if u.source == "meaning" && all_declined {
                    if let Some((intent, source)) = u.before_meaning.clone() {
                        let mut back = u.clone();
                        back.intent = intent;
                        back.source = source;
                        back.before_meaning = None;
                        let mut out = self.answer_ctx(text, &back, entries, t0, t_understand, history, attachments, depth, stack);
                        out["understanding"]["meaning_declined"] = json!(routes.iter().map(|r| format!("{}:{}", r.component, r.capability)).collect::<Vec<_>>());
                        return out;
                    }
                }
                (s, a, x)
            }
            Intent::Handoff { route } => self.handoff_ctx(understand::strip_quotes(text), route, entries, depth, stack),
            Intent::Greeting => ("ok".to_string(), json!({"greeting": greeting(u.language)}), Value::Null),
            Intent::Instruct => self.generate_fallback_ctx(text, u.language, "this is a task for the language model", history, depth, stack),
            Intent::Unknown => {
                let reason = if u.source == "model" { "this request is outside what Aurioun Core One handles" } else { "no built-in skill or installed Expert matches this request" };
                self.generate_fallback_ctx(text, u.language, reason, history, depth, stack)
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
    fn ask_plan_ctx(&self, text: &str, clauses: &[String], t0: Instant, history: &[Turn], attachments: &[Attachment], depth: u32, stack: &[String]) -> Value {
        let entries = self.entries();
        let us: Vec<Understanding> = std::thread::scope(|s| {
            let hs: Vec<_> = clauses.iter().map(|c| s.spawn(|| self.understand_ctx(c, c, &entries, depth, stack))).collect();
            hs.into_iter().map(|h| h.join().expect("understanding thread")).collect()
        });
        let kinds: Vec<&str> = us.iter().map(Understanding::kind).collect();
        let vocab = planner::Vocab::from_entries(&entries);
        let steps = planner::build(clauses, &kinds, &vocab);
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
                        s.spawn(move || (st.index, self.run_step_ctx(st, u, done, entries, history, attachments, depth, stack)))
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

    fn run_step_ctx(&self, st: &planner::Step, u: &Understanding, done: &[Value], entries: &[Entry], history: &[Turn], attachments: &[Attachment], depth: u32, stack: &[String]) -> Value {
        let t0 = Instant::now();
        if st.kind == planner::StepKind::Ask {
            return self.answer_ctx(&st.text, u, entries, t0, 0.0, history, attachments, depth, stack);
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
                          Some("this refers to an earlier result, but the request contains none".into()));
        };
        let src = &done[dep];
        if matches!(src["status"].as_str(), Some("error" | "skipped") | None) {
            return finish(out, json!({"type": st.kind.name()}), "skipped", Value::Null, Some(format!("step s{} did not produce a result", dep + 1)));
        }
        let (fields, empty_markers) = step_fields_and_markers(src, entries);
        let field = |name: &str| fields.get(name).filter(|v| v.is_number()).map(|v| v.to_string());
        match st.kind {
            planner::StepKind::RememberFrom => {
                let source_text = done[dep]["request"]["text"].as_str().unwrap_or("").to_string();
                let facts: Vec<String> = fields
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, v)| !v.is_null() && !v.as_str().is_some_and(|s| empty_markers.iter().any(|m| m == s)))
                    .map(|(k, v)| format!("{k}: {}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
                    .collect();
                let note = if facts.is_empty() { source_text } else { format!("{source_text} [{}]", facts.join("; ")) };
                match self.remember_with_ctx(&note, "plan", depth, stack) {
                    Ok(rec) => finish(out, json!({"type": "remember", "text": note}), "ok", json!({"remembered": rec}), None),
                    Err(e) => finish(out, json!({"type": "remember", "text": note}), "error", Value::Null, Some(e.message)),
                }
            }
            planner::StepKind::Derived(d) => {
                let vocab = planner::Vocab::from_entries(entries);
                let Some(def) = vocab.derived.get(d) else {
                    return finish(out, json!({"type": "calculate"}), "error", Value::Null, Some("the Expert that declared this calculation is gone".into()));
                };
                let (expression, inputs) = match substitute_derived(&def.expression, &fields) {
                    Ok(v) => v,
                    Err(name) => return finish(out, json!({"type": "calculate"}), "abstained", Value::Null, Some(format!("step s{} found no {name}", dep + 1))),
                };
                match logic::evaluate(&expression) {
                    Ok(v) => finish(out, json!({"type": "calculate", "expression": expression, "derived": def.name}), "ok",
                                    json!({"expression": expression, "result": v.to_json(), "unit": def.unit, "inputs": inputs}), None),
                    Err(e) => finish(out, json!({"type": "calculate", "expression": expression}), "error", Value::Null, Some(e.message)),
                }
            }
            planner::StepKind::CalculateFrom => match planner::substitute(&st.text, &planner::Vocab::from_entries(entries), |f| field(f)) {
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
    fn delegate_ctx(&self, text: &str, routes: &[Route], entries: &[Entry], attachments: &[Attachment], depth: u32, stack: &[String]) -> (String, Value, Value) {
        let results: Vec<Value> = std::thread::scope(|s| {
            let handles: Vec<_> = routes
                .iter()
                .map(|r| s.spawn(move || self.run_route_ctx(text, r, entries, attachments, depth, stack)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| json!({"ok": false, "error": {"code": "INTERNAL", "message": "worker panicked"}}))).collect()
        });
        // A single capability with an empty `output_path` is a tool, not a panel of fields
        // to reconcile: its output is the answer (a file list, a path, an approval plan).
        // Flattening would drop arrays and nested objects (e.g. `files`, `sheets`, `plan`).
        if routes.len() == 1 {
            if let Some(r) = results.first().filter(|r| r["ok"] == json!(true)) {
                let (comp, cap) = (r["component"].as_str().unwrap_or("?"), r["capability"].as_str().unwrap_or(""));
                let direct = entries
                    .iter()
                    .find(|e| e.id == comp)
                    .and_then(|e| e.manifest.as_ref())
                    .and_then(|m| m.capabilities.iter().find(|c| c.name == cap))
                    .and_then(|c| c.routing.as_ref())
                    .is_some_and(|rt| rt.output_path.is_empty());
                if direct {
                    let output = &r["answer"];
                    let status = output["status"].as_str().unwrap_or("ok").to_string();
                    let plan = vec![json!({"step": format!("{comp}:{cap}"), "depends_on": [], "parallel": true})];
                    return (
                        status,
                        output.clone(),
                        json!({"plan": plan, "steps": results, "source": format!("{}@{}", comp, r["version"].as_str().unwrap_or("?"))}),
                    );
                }
            }
        }
        let answers: Vec<orchestrator::Answer> = results
            .iter()
            .filter(|r| r["ok"] == json!(true))
            .map(|r| {
                let (comp, cap) = (r["component"].as_str().unwrap_or("?"), r["capability"].as_str().unwrap_or(""));
                let capability = entries.iter().find(|e| e.id == comp).and_then(|e| e.manifest.as_ref())
                    .and_then(|m| m.capabilities.iter().find(|c| c.name == cap));
                let fallback = capability.and_then(|c| c.routing.as_ref()).is_some_and(|r| r.fallback);
                let source = if fallback { format!("{comp}:{cap} (fallback)") } else { format!("{comp}:{cap}") };
                let mut a = orchestrator::flatten(&source, &r["answer"], self.cfg.min_confidence);
                a.fallback = fallback;
                a.accuracy = capability.and_then(|c| c.accuracy.as_ref()).map(|x| x.fields.clone()).unwrap_or_default();
                a
            })
            .collect();
        let (mut status, merged, mut report) = orchestrator::reconcile(&answers);
        let failed = results.iter().filter(|r| r["ok"] != json!(true)).count();
        if failed > 0 && !answers.is_empty() {
            if status == "ok" {
                status = "partial".to_string(); // some Experts answered, others failed
            }
            if let Some(obj) = report.as_object_mut() {
                obj.insert("partial".into(), json!(true));
                obj.insert("failed_steps".into(), json!(failed));
            }
        }
        let plan: Vec<Value> = routes
            .iter()
            .map(|r| json!({"step": format!("{}:{}", r.component, r.capability), "depends_on": [], "parallel": true}))
            .collect();
        (status, merged, json!({"plan": plan, "steps": results, "reconciliation": report}))
    }

    fn run_route_ctx(&self, text: &str, r: &Route, entries: &[Entry], attachments: &[Attachment], depth: u32, stack: &[String]) -> Value {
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
        let input = fill_template(&routing.input_template, text, attachments);
        let caller = crate::runtime::Caller { component: None, provider: Some(&entry.id), depth, approved: false, stack };
        match crate::runtime::run(&self.cfg, &self.supervisor, entries, &cap.name, &input, &caller) {
            Err(e) => fail(e),
            Ok(res) => {
                let output = &res["output"];
                let answer = if output.get("needs_approval") == Some(&Value::Bool(true)) || routing.output_path.is_empty() {
                    output.clone()
                } else {
                    let Some(a) = output.pointer(&routing.output_path).cloned() else {
                        return fail(CoreError::new(ErrorCode::Internal, format!("output has nothing at {}", routing.output_path)));
                    };
                    a
                };
                let mut b = base.clone();
                b["ok"] = json!(true);
                b["version"] = res["version"].clone();
                b["cold_start"] = res["cold_start"].clone();
                b["latency_ms"] = res["latency_ms"].clone();
                b["answer"] = answer;
                b
            }
        }
    }

    /// Call one capability directly with structured input (input and output are validated).
    pub fn invoke(&self, capability: &str, input: &Value, component: Option<&str>) -> Result<Value> {
        self.invoke_ctx(capability, input, component, 0, &[])
    }

    fn invoke_ctx(&self, capability: &str, input: &Value, component: Option<&str>, depth: u32, stack: &[String]) -> Result<Value> {
        self.dispatch(capability, input, None, component, depth, stack)
    }

    /// Connect components to the Core: their calls (ACP `call`) and events go through this
    /// Engine. Call once, right after wrapping the Engine in an Arc.
    pub fn attach(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let dispatch: Arc<crate::runtime::Dispatch> = Arc::new(move |cap: &str, input: &Value, from: Option<&str>, provider: Option<&str>, depth: u32, stack: &[String]| {
            let Some(e) = me.upgrade() else { return err(ErrorCode::Unavailable, "the Core is shutting down") };
            e.dispatch(cap, input, from, provider, depth, stack)
        });
        self.supervisor.set_call_hook(crate::runtime::call_hook(Arc::clone(&dispatch)));
        if let Some(rx) = self.event_rx.lock().unwrap().take() {
            crate::runtime::start_event_bus(self.cfg.clone(), dispatch, rx, Arc::clone(&self.recent_events));
        }
    }

    /// Run a capability for a user (`from` None) or a component: `core.*` here, everything
    /// else through the shared runtime path (schemas, approvals, audit).
    pub fn dispatch(&self, capability: &str, input: &Value, from: Option<&str>, provider: Option<&str>, depth: u32, stack: &[String]) -> Result<Value> {
        if let Some(name) = capability.strip_prefix("core.") {
            let out = self.core_capability(name, input, from, depth, stack)?;
            return Ok(json!({"component": "core", "version": crate::CORE_VERSION, "cold_start": false, "latency_ms": 0.0, "output": out}));
        }
        let entries = self.entries();
        crate::runtime::run(&self.cfg, &self.supervisor, &entries, capability, input,
                            &crate::runtime::Caller { component: from, provider, depth, approved: false, stack })
    }

    fn core_capability(&self, name: &str, input: &Value, from: Option<&str>, depth: u32, stack: &[String]) -> Result<Value> {
        let s = |k: &str| input.get(k).and_then(Value::as_str).ok_or_else(|| CoreError::new(ErrorCode::InvalidInput, format!("'{k}' is required")));
        let approver = |from: Option<&str>| -> Result<()> {
            match from {
                None => Ok(()),
                Some(c) if self.cfg.permissions.approvers.iter().any(|a| a == c) => Ok(()),
                Some(c) => err(ErrorCode::InvalidInput, format!("'{c}' is not in permissions.approvers")),
            }
        };
        match name {
            "ask" => Ok(self.ask_ctx(s("text")?, depth, stack)),
            "status" => Ok(self.status()),
            "approvals" => {
                if let Some(c) = from {
                    if !self.cfg.permissions.approvers.iter().any(|a| a == c) {
                        crate::permissions::audit(&self.cfg, json!({"event": "core.approvals.denied", "caller": c}));
                        return err(ErrorCode::InvalidInput, format!("'{c}' is not in permissions.approvers"));
                    }
                }
                Ok(self.approvals())
            }
            "approve" => {
                approver(from)?;
                self.approve(s("id")?)
            }
            "reject" => {
                approver(from)?;
                self.reject(s("id")?)
            }
            "events" => {
                if let Some(c) = from {
                    if !self.cfg.permissions.approvers.iter().any(|a| a == c) {
                        crate::permissions::audit(&self.cfg, json!({"event": "core.events.denied", "caller": c}));
                        return err(ErrorCode::InvalidInput, format!("'{c}' is not in permissions.approvers"));
                    }
                }
                Ok(self.events(input.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize))
            }
            "remember" => {
                let text = s("text")?;
                let opt_str = |k: &str| input.get(k).and_then(Value::as_str).map(|x| x.to_string());
                let is_approver = from.is_some_and(|c| self.cfg.permissions.approvers.iter().any(|a| a == c));
                let req_tier = opt_str("tier").unwrap_or_else(|| if from.is_some() && !is_approver { "domain".into() } else { "shared".into() });
                if req_tier == "eval" {
                    crate::permissions::audit(&self.cfg, json!({"event": "core.remember.denied", "caller": from.unwrap_or("api"), "reason": "eval tier is system-only"}));
                    return err(ErrorCode::InvalidInput, "eval tier cannot be written via core.remember");
                }
                if !matches!(req_tier.as_str(), "shared" | "domain") {
                    return err(ErrorCode::InvalidInput, "tier must be 'shared' or 'domain'");
                }
                if let Some(comp) = from {
                    if req_tier == "shared" && !is_approver {
                        crate::permissions::audit(&self.cfg, json!({"event": "core.remember.denied", "caller": comp, "reason": "only approvers may write shared tier"}));
                        return err(ErrorCode::InvalidInput, format!("'{comp}' may write 'domain' memory only (not 'shared')"));
                    }
                    if let Some(target_comp) = opt_str("component") {
                        if target_comp != comp && !is_approver {
                            crate::permissions::audit(&self.cfg, json!({"event": "core.remember.denied", "caller": comp, "target": target_comp}));
                            return err(ErrorCode::InvalidInput, format!("'{comp}' cannot write memory owned by '{target_comp}'"));
                        }
                    }
                }
                let mut scope = MemoryScope::for_edition(&self.cfg.edition);
                scope.tier = req_tier.clone();
                scope.tenant_id = opt_str("tenant_id");
                scope.user_id = opt_str("user_id");
                scope.session_id = opt_str("session_id");
                scope.domain = opt_str("domain").or_else(|| if req_tier == "domain" { from.map(str::to_string) } else { None });
                scope.component = if req_tier == "domain" {
                    opt_str("component").or_else(|| from.map(str::to_string))
                } else {
                    None
                };
                self.remember_scoped_ctx(text, from.unwrap_or("api"), scope, depth, stack)
            }
            "recall" => {
                let query = s("query")?;
                let opt_str = |k: &str| input.get(k).and_then(Value::as_str).map(|x| x.to_string());
                let req_tier = opt_str("tier").unwrap_or_else(|| "shared".into());
                if req_tier == "eval" && from.is_some() {
                    crate::permissions::audit(&self.cfg, json!({"event": "core.recall.denied", "caller": from.unwrap_or("?"), "tier": "eval"}));
                    return err(ErrorCode::InvalidInput, "components cannot read eval memory tier");
                }
                if let Some(comp) = from {
                    let is_approver = self.cfg.permissions.approvers.iter().any(|a| a == comp);
                    if req_tier == "domain" {
                        if let Some(target) = opt_str("component") {
                            if target != comp && !is_approver {
                                crate::permissions::audit(&self.cfg, json!({"event": "core.recall.denied", "caller": comp, "target": target}));
                                return err(ErrorCode::InvalidInput, format!("'{comp}' is denied access to '{target}' domain memory"));
                            }
                        }
                        if let Some(dom) = opt_str("domain") {
                            if dom != comp && !is_approver {
                                crate::permissions::audit(&self.cfg, json!({"event": "core.recall.denied", "caller": comp, "domain": dom}));
                                return err(ErrorCode::InvalidInput, format!("'{comp}' is denied access to '{dom}' domain memory"));
                            }
                        }
                    }
                }
                let k = input.get("k").and_then(Value::as_u64).unwrap_or(5).clamp(1, 50) as usize;
                let filter = MemoryFilter {
                    tier: Some(req_tier.clone()),
                    edition: Some(self.cfg.edition.clone()),
                    tenant_id: opt_str("tenant_id"),
                    user_id: opt_str("user_id"),
                    session_id: opt_str("session_id"),
                    domain: opt_str("domain").or_else(|| if req_tier == "domain" { from.map(str::to_string) } else { None }),
                    component: if req_tier == "domain" {
                        opt_str("component").or_else(|| from.map(str::to_string))
                    } else {
                        None
                    },
                };
                Ok(json!({"memories": self.search_memory_scoped_ctx(query, k, &filter, depth, stack)?}))
            }
            // Every capability a component may call, with schemas: what an agent offers its model.
            "capabilities" => {
                let mut caps = Vec::new();
                for e in self.entries().iter().filter(|e| e.usable() && Some(e.id.as_str()) != from) {
                    let m = e.manifest.as_ref().unwrap();
                    for c in &m.capabilities {
                        caps.push(json!({"capability": c.name, "component": e.id, "kind": m.kind, "description": c.description, "input_schema": c.input_schema}));
                    }
                }
                caps.push(json!({"capability": "core.ask", "component": "core", "kind": "core", "description": "Understand and answer a free-text request with the Experts (listings, calculations, memory...).", "input_schema": {"type": "object", "required": ["text"], "properties": {"text": {"type": "string"}}}}));
                caps.push(json!({"capability": "core.remember", "component": "core", "kind": "core", "description": "Save a note to memory.", "input_schema": {"type": "object", "required": ["text"], "properties": {"text": {"type": "string"}}}}));
                caps.push(json!({"capability": "core.recall", "component": "core", "kind": "core", "description": "Search the notes in memory.", "input_schema": {"type": "object", "required": ["query"], "properties": {"query": {"type": "string"}}}}));
                Ok(json!({"capabilities": caps}))
            }
            other => err(ErrorCode::UnknownCapability, format!("no core capability '{other}'")),
        }
    }

    // ---- approvals and events -------------------------------------------------------------

    pub fn approvals(&self) -> Value {
        json!({"pending": crate::permissions::list_pending(&self.cfg), "policy": self.cfg.permissions.approval})
    }

    /// Run a pending action as approved.
    pub fn approve(&self, id: &str) -> Result<Value> {
        let rec = crate::permissions::take_pending(&self.cfg, id, "approved")?;
        let entries = self.entries();
        let r = crate::runtime::run(&self.cfg, &self.supervisor, &entries, rec["capability"].as_str().unwrap_or(""), &rec["input"],
                                    &crate::runtime::Caller { component: None, provider: rec["component"].as_str(), depth: 0, approved: true, stack: &[] })?;
        Ok(json!({"approved": id, "result": r}))
    }

    pub fn reject(&self, id: &str) -> Result<Value> {
        crate::permissions::take_pending(&self.cfg, id, "rejected").map(|_| json!({"rejected": id}))
    }

    pub fn events(&self, limit: usize) -> Value {
        let r = self.recent_events.lock().unwrap();
        json!({"events": r.iter().rev().take(limit).cloned().collect::<Vec<_>>(), "rules": self.cfg.events.rules.len()})
    }

    // ---- conversations ----------------------------------------------------------------

    /// Every conversation kept on disk, most recently updated first.
    pub fn conversations(&self) -> Value {
        json!({"conversations": self.conversations.list(), "dir": self.conversations.dir().display().to_string()})
    }

    /// The turns of one conversation.
    pub fn conversation(&self, id: &str) -> Result<Value> {
        let id = conversation::clean_id(id).ok_or_else(|| CoreError::new(ErrorCode::BadRequest, "bad conversation id"))?;
        let turns: Vec<Value> = self.conversations.get(&id).iter().map(Turn::json).collect();
        Ok(json!({"id": id, "turns": turns}))
    }

    /// Forget a conversation (its turns stop being given to the language model).
    pub fn clear_conversation(&self, id: &str) -> Result<Value> {
        let id = conversation::clean_id(id).ok_or_else(|| CoreError::new(ErrorCode::BadRequest, "bad conversation id"))?;
        let removed = self.conversations.clear(&id).map_err(|e| CoreError::new(ErrorCode::Internal, e.to_string()))?;
        Ok(json!({"cleared": id, "removed_turns": removed}))
    }

    /// Start every usable persistent component (event sources). Returns what started.
    pub fn start_persistent(&self) -> Value {
        let mut out = Vec::new();
        for e in self.entries().iter().filter(|e| e.usable() && e.manifest.as_ref().is_some_and(|m| m.persistent)) {
            if let Some(m) = e.manifest.as_ref() {
                if let Err(er) = crate::permissions::grant_for(&self.cfg, m) {
                    out.push(json!({"component": e.id, "ok": false, "skipped": true, "error": er.to_string()}));
                    continue;
                }
            }
            let r = self.supervisor.preload(e);
            out.push(json!({"component": e.id, "ok": r.is_ok(), "error": r.err().map(|x| x.to_string())}));
        }
        json!(out)
    }

    pub fn capabilities(&self) -> Value {
        let mut caps = vec![
            json!({"capability": "core.calculate", "provider": "core", "description": "Arithmetic and comparisons"}),
            json!({"capability": "core.memory", "provider": "core", "description": "Remember and recall notes"}),
        ];
        for e in self.entries().iter().filter(|e| e.usable()) {
            for c in &e.manifest.as_ref().unwrap().capabilities {
                let mut cap = json!({"capability": c.name, "provider": e.id, "version": e.active, "description": c.description});
                // measured per-field accuracy, so callers that merge readers can weigh them
                if let Some(a) = &c.accuracy {
                    cap["accuracy"] = json!({"measured_on": a.measured_on, "fields": a.fields});
                }
                caps.push(cap);
            }
        }
        json!({"capabilities": caps})
    }

    pub fn remember(&self, text: &str) -> Result<Value> {
        self.remember_with_ctx(text, "api", 0, &[])
    }

    pub fn remember_scoped(&self, text: &str, mut scope: MemoryScope) -> Result<Value> {
        scope.edition = self.cfg.edition.clone();
        self.remember_scoped_ctx(text, "api", scope, 0, &[])
    }

    pub fn recall(&self, query: &str, k: usize) -> Result<Value> {
        Ok(json!({"memories": self.search_memory_ctx(query, k, 0, &[])?}))
    }

    pub fn recall_scoped(&self, query: &str, k: usize, filter: &MemoryFilter) -> Result<Value> {
        let mut enforced = filter.clone();
        enforced.edition = Some(self.cfg.edition.clone());
        Ok(json!({"memories": self.search_memory_scoped_ctx(query, k, &enforced, 0, &[])?}))
    }

    pub fn delete_memory(&self, id: u64) -> Result<bool> {
        self.memory.delete(id)
    }

    pub fn compact_memory(&self) -> Result<Value> {
        self.memory.compact()
    }

    // ---- learned understanding (optional text-encoder Expert) --------------------------

    /// `text.intent` prediction, or None when no encoder is installed or it fails (the
    /// Core then keeps its rule and keyword understanding).
    /// Ranked intents and the sentence embedding (one encoder pass), or None without an
    /// encoder.
    fn model_intent_ctx(&self, text: &str, depth: u32, stack: &[String]) -> Option<(Vec<(String, f64)>, Option<Vec<f32>>)> {
        let r = self.invoke_ctx("text.intent", &json!({"texts": [text], "with_embedding": true}), None, depth, stack).ok()?;
        let p = r.pointer("/output/predictions/0")?;
        let embedding = p["embedding"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect::<Vec<f32>>()).filter(|v| !v.is_empty());
        let mut ranked: Vec<(String, f64)> = p["ranked"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| Some((x["intent"].as_str()?.to_string(), x["p"].as_f64()?)))
            .collect();
        if ranked.is_empty() {
            ranked.push((p["intent"].as_str()?.to_string(), p["confidence"].as_f64()?));
        }
        Some((ranked, embedding))
    }

    /// Sentence embedding for semantic memory, or None without an encoder.
    fn embed_ctx(&self, text: &str, depth: u32, stack: &[String]) -> Option<Vec<f32>> {
        let r = self.invoke_ctx("text.embed", &json!({"texts": [text]}), None, depth, stack).ok()?;
        let v: Vec<f32> = r.pointer("/output/embeddings/0")?.as_array()?.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect();
        (!v.is_empty()).then_some(v)
    }

    fn remember_with_ctx(&self, text: &str, source: &str, depth: u32, stack: &[String]) -> Result<Value> {
        self.remember_scoped_ctx(text, source, MemoryScope::for_edition(&self.cfg.edition), depth, stack)
    }

    fn remember_scoped_ctx(&self, text: &str, source: &str, mut scope: MemoryScope, depth: u32, stack: &[String]) -> Result<Value> {
        scope.edition = self.cfg.edition.clone();
        let vec = self.embed_ctx(text.trim(), depth, stack);
        self.memory.add_scoped(text, source, vec.as_deref(), scope)
    }

    fn search_memory_ctx(&self, query: &str, k: usize, depth: u32, stack: &[String]) -> Result<Vec<Value>> {
        let filter = MemoryFilter {
            tier: Some("shared".into()),
            edition: Some(self.cfg.edition.clone()),
            ..Default::default()
        };
        self.search_memory_scoped_ctx(query, k, &filter, depth, stack)
    }

    fn search_memory_scoped_ctx(&self, query: &str, k: usize, filter: &MemoryFilter, depth: u32, stack: &[String]) -> Result<Vec<Value>> {
        let vec = self.embed_ctx(query, depth, stack);
        self.memory.search_scoped(query, k, vec.as_deref(), filter)
    }

    /// An Expert takes the whole request; its output is the answer (status, reason and
    /// notes lifted to the top level, like the Core's own answers).
    fn handoff_ctx(&self, text: &str, route: &Route, entries: &[Entry], depth: u32, stack: &[String]) -> (String, Value, Value) {
        let template = entries.iter().find(|e| e.id == route.component).and_then(|e| e.manifest.as_ref())
            .and_then(|m| m.capabilities.iter().find(|c| c.name == route.capability)).and_then(|c| c.routing.as_ref()).map(|r| r.input_template.clone())
            .unwrap_or(json!({"text": "$TEXT"}));
        match self.invoke_ctx(&route.capability, &fill_template(&template, text, &[]), Some(&route.component), depth, stack) {
            Ok(r) => {
                let mut out = r["output"].clone();
                let status = out["status"].as_str().unwrap_or("ok").to_string();
                let mut extra = json!({"source": format!("{}@{}", r["component"].as_str().unwrap_or("?"), r["version"].as_str().unwrap_or("?"))});
                if let Some(o) = out.as_object_mut() {
                    for k in ["status", "reason", "notes", "checked_by", "language_model"] {
                        if let Some(v) = o.remove(k).filter(|v| !v.is_null()) {
                            if k != "status" {
                                extra[k] = v;
                            }
                        }
                    }
                }
                (status, out, extra)
            }
            Err(e) => ("error".to_string(), Value::Null, json!({"error": e.to_json()})),
        }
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
                let was_running = self.supervisor.is_running(&e.id);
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
                if !was_running {
                    self.supervisor.stop(&e.id);
                }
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
            "edition": self.cfg.edition,
            "uptime_s": self.started.elapsed().as_secs(),
            "hardware": crate::hw::report(),
            "runtime": self.supervisor.status(),
            "memory_provider": self.memory.describe(),
        })
    }

    pub fn config_json(&self) -> Value {
        let mut v = serde_json::to_value(&self.cfg).unwrap_or(Value::Null);
        if let Some(conns) = v.pointer_mut("/permissions/db/connections").and_then(Value::as_object_mut) {
            for val in conns.values_mut() {
                if let Some(s) = val.as_str() {
                    *val = json!(crate::permissions::redact_connection(s));
                }
            }
        }
        if let Some(obj) = v.as_object_mut() {
            if self.cfg.effective_api_token().is_some() {
                obj.insert("api_token".into(), json!("***"));
            } else {
                obj.remove("api_token");
            }
        }
        v
    }

    /// Nothing understood the request: ask the local language model, if one is installed
    /// and `language_model.fallback` is on. Its answer is marked unverified (no Expert
    /// checked it). Without a model the request is abstained, as before.
    fn generate_fallback_ctx(&self, text: &str, language: &str, reason: &str, history: &[Turn], depth: u32, stack: &[String]) -> (String, Value, Value) {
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
            "ar" | "mixed" => "Arabic",
            "fr" => "French",
            _ => "the user's language",
        };
        let active_comps: Vec<String> = self.entries().into_iter().filter(|e| e.usable()).map(|e| e.id).collect();
        let tools_summary = if active_comps.is_empty() {
            "built-in calculation and memory notes".to_string()
        } else {
            format!("built-in calculation, memory notes, and installed components ({})", active_comps.join(", "))
        };
        let system = format!(
            "You are the language model inside Aurioun Core One, a local assistant with {tools_summary}. \
             Answer briefly and plainly in {lang}. If you do not know, say so; never invent facts, figures or laws."
        );
        // Earlier turns of the conversation, so a follow-up ("and add a column", "نفس
        // الشيء بصيغة أخرى") is answered with the messages before it. The whole prompt is
        // held to what the local model's context can take: a pasted file is cut, and the
        // answer says so, instead of the model refusing with "exceeds the context size".
        let asked = understand::strip_quotes(text);
        let (kept, asked_budget) = fit_history(history, FALLBACK_PROMPT_CHARS, FALLBACK_MIN_ASKED_CHARS);
        let mut messages = vec![json!({"role": "system", "content": system})];
        for t in &kept {
            let role = if t.role == "core" { "assistant" } else { "user" };
            messages.push(json!({"role": role, "content": t.text}));
        }
        let cut = fit_chars(&asked, asked_budget);
        let truncated = cut.chars().count() < asked.chars().count();
        messages.push(json!({"role": "user", "content": cut}));
        let input = json!({"messages": messages, "max_tokens": 384, "temperature": 0.3});
        match self.invoke_ctx("text.generate", &input, None, depth, stack) {
            Ok(r) => {
                let out = &r["output"];
                let mut note = "generated by the local language model; no Expert checked this answer".to_string();
                if truncated {
                    note.push_str("; the request was cut to fit the local model's context");
                }
                (
                    "ok".to_string(),
                    json!({"generated": out["text"], "model": out["model"], "tokens_per_s": out["tokens_per_s"], "truncated": truncated}),
                    json!({"verified": false, "source": format!("{}@{}", r["component"].as_str().unwrap_or("?"), r["version"].as_str().unwrap_or("?")),
                           "note": note}),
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

    fn project_root(&self) -> std::path::PathBuf {
        crate::config::find_root(&self.cfg.data_dir)
            .or_else(|| self.cfg.source.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()))
            .or_else(|| std::env::current_dir().ok().and_then(|d| crate::config::find_root(&d)))
            .unwrap_or_else(|| std::path::PathBuf::from("."))
    }

    /// List evaluation and training test sets with their parsed rows.
    pub fn eval_sets(&self) -> Result<Value> {
        let root = self.project_root();
        let mut sets = Vec::new();

        let sets_dir = root.join("eval").join("sets");
        if sets_dir.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&sets_dir) {
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for entry in entries {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "jsonl") {
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            let rows: Vec<Value> = content
                                .lines()
                                .filter(|l| !l.trim().is_empty())
                                .filter_map(|l| serde_json::from_str(l).ok())
                                .collect();
                            let name = entry.file_name().to_string_lossy().to_string();
                            let rel = format!("eval/sets/{name}");
                            sets.push(json!({
                                "id": name,
                                "name": name,
                                "path": rel,
                                "count": rows.len(),
                                "rows": rows,
                            }));
                        }
                    }
                }
            }
        }

        let training_dir = root.join("training");
        if training_dir.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&training_dir) {
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for entry in entries {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.contains("_test") && path.extension().is_some_and(|ext| ext == "jsonl") {
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            let rows: Vec<Value> = content
                                .lines()
                                .filter(|l| !l.trim().is_empty())
                                .filter_map(|l| serde_json::from_str(l).ok())
                                .collect();
                            let rel = format!("training/{name}");
                            sets.push(json!({
                                "id": name,
                                "name": name,
                                "path": rel,
                                "count": rows.len(),
                                "rows": rows,
                            }));
                        }
                    }
                }
            }
        }

        Ok(json!({"sets": sets}))
    }

    /// List stored evaluation results with their contents.
    pub fn eval_results(&self) -> Result<Value> {
        let root = self.project_root();
        let results_dir = root.join("eval").join("results");
        let mut results = Vec::new();
        if results_dir.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&results_dir) {
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for entry in entries {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "json") {
                        let file_name = entry.file_name().to_string_lossy().to_string();
                        let label = file_name.strip_suffix(".json").unwrap_or(&file_name).to_string();
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            if let Ok(val) = serde_json::from_str::<Value>(&content) {
                                results.push(json!({
                                    "file": file_name,
                                    "label": label,
                                    "content": val,
                                }));
                            }
                        }
                    }
                }
            }
        }
        Ok(json!({"results": results}))
    }

    /// Save an evaluation run report to eval/results/<label>.json.
    pub fn save_eval_result(&self, label: &str, report: &Value) -> Result<Value> {
        let is_valid = !label.is_empty()
            && label.len() <= 64
            && !label.starts_with('.')
            && !label.contains("..")
            && label.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_' || c == '-');
        if !is_valid {
            return err(ErrorCode::BadRequest, "label must match [a-z0-9._-]{1,64} without leading '.' or '..'");
        }

        let root = self.project_root();
        let results_dir = root.join("eval").join("results");
        std::fs::create_dir_all(&results_dir)?;
        let out_path = results_dir.join(format!("{label}.json"));
        let text = serde_json::to_string_pretty(report)?;
        std::fs::write(&out_path, text + "\n")?;
        Ok(json!({"saved": format!("eval/results/{label}.json"), "label": label}))
    }

    /// Read the last lines from data/audit.jsonl.
    pub fn audit_log(&self, limit: usize) -> Result<Value> {
        let path = self.cfg.data_dir.join("audit.jsonl");
        if !path.exists() {
            return Ok(json!({"entries": []}));
        }
        let content = std::fs::read_to_string(&path)?;
        let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
        let start = lines.len().saturating_sub(limit);
        let entries: Vec<Value> = lines[start..]
            .iter()
            .map(|s| serde_json::from_str(s).unwrap_or_else(|_| json!({"raw": s})))
            .collect();
        Ok(json!({"entries": entries}))
    }

    pub fn feedback_queue(&self) -> Result<Value> {
        crate::feedback::queue(&self.cfg)
    }

    pub fn feedback_verify(&self, id: &str, reason: &str, actor: &str) -> Result<Value> {
        crate::feedback::verify(&self.cfg, id, reason, actor)
    }

    pub fn feedback_reject(&self, id: &str, reason: &str, actor: &str) -> Result<Value> {
        crate::feedback::reject(&self.cfg, id, reason, actor)
    }

    pub fn feedback_promote(&self, since: &str, actor: &str) -> Result<Value> {
        let root = self.project_root();
        crate::feedback::promote(&self.cfg, &root, since, actor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_prompt_fits_the_local_context() {
        let turn = |role: &str, text: &str| Turn { at: 0, role: role.into(), text: text.into() };
        let long = "x".repeat(4_000);
        // The newest turns are kept, oldest first, and the request always keeps its space.
        let turns = [turn("user", &long), turn("core", &long), turn("user", &long)];
        let (kept, budget) = fit_history(&turns, 6_000, 1_500);
        assert_eq!(kept.len(), 1, "only the newest turn fits");
        assert_eq!(budget, 2_000);
        // A 25 KB attachment is cut, not refused by the model.
        let asked = fit_chars(&"a".repeat(25_000), budget);
        assert_eq!(asked.chars().count(), 2_000);
        assert!(asked.ends_with('…'));
        assert_eq!(fit_chars("short", 100), "short");
    }

    #[test]
    fn attachment_templates_fill_every_file() {
        let a = Attachment { path: std::path::PathBuf::from("C:/x/first.kml"), name: "first.kml".into() };
        let b = Attachment { path: std::path::PathBuf::from("C:/x/second.csv"), name: "second.csv".into() };
        let t = json!({
            "files": "$ATTACHMENTS",
            "paths": "$ATTACHMENT_PATHS",
            "names": "$ATTACHMENT_NAMES",
            "one": "$ATTACHMENT",
            "label": "$ATTACHMENT_NAME",
            "dest": "$DESKTOP"
        });
        let v = fill_template(&t, "the request", &[a, b]);
        assert_eq!(v["files"][0]["name"], "first.kml");
        assert_eq!(v["files"][1]["path"], "C:/x/second.csv");
        assert_eq!(v["paths"][1], "C:/x/second.csv");
        assert_eq!(v["names"][0], "first.kml");
        assert_eq!(v["one"], "C:/x/first.kml");
        assert_eq!(v["label"], "first.kml");
        assert!(v["dest"].as_str().unwrap().ends_with("Desktop"));
        // No file: the list is empty, not the literal variable.
        let none = fill_template(&json!({"files": "$ATTACHMENTS"}), "x", &[]);
        assert_eq!(none["files"], json!([]));
    }

    #[test]
    fn an_attachment_never_decides_the_route() {
        // 25 KB of KML matched the order-list pattern of the commerce Expert once, and the
        // whole request was handed to it. Routing is judged on the request, not the file.
        let kml = "<kml>Order 1 karim 2 phones</kml> … Order 2 sara 3 phones";
        let combined = format!("Analyse ce fichier et fais un Excel\n\n{kml}");
        assert_eq!(routing_text("Analyse ce fichier et fais un Excel", &combined), "Analyse ce fichier et fais un Excel");
        assert!(!routing_text("Analyse ce fichier", &combined).contains("Order"));
        // A bare file (no request) is still routed on its own text.
        assert_eq!(routing_text("   ", &combined), combined.as_str());
    }

    #[test]
    fn substitute_derived_respects_identifier_boundaries() {
        let fields = json!({"price": 1000, "price_per_m2": 50, "area_m2": 200});
        let (expr, inputs) = substitute_derived("price + price_per_m2 * 2 / area_m2", &fields).unwrap();
        assert_eq!(expr, "1000 + 50 * 2 / 200");
        assert_eq!(inputs["price"], 1000);
        assert_eq!(inputs["price_per_m2"], 50);
        assert_eq!(inputs["area_m2"], 200);
        assert_eq!(substitute_derived("price + missing_field", &fields).unwrap_err(), "missing_field");
    }

    #[test]
    fn attachment_names_cannot_be_windows_devices_or_escape_the_folder() {
        // `CON`, `NUL`, `COM1` … are devices even inside a directory and with an extension.
        for (raw, want) in [("CON", "_CON"), ("nul", "_nul"), ("COM1.txt", "_COM1.txt"), ("LPT9", "_LPT9"), ("report.csv", "report.csv")] {
            assert_eq!(safe_file_name(raw), want, "{raw:?}");
        }
        assert_eq!(safe_file_name("  "), "attachment");
        assert_eq!(safe_file_name("../../x"), "x");
        assert!(!safe_file_name("a\\b/c").contains(['/', '\\']));
    }
}
