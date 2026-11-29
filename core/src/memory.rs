//! Memory providers and hybrid 3-tier isolation.
//!
//! Tier A ("shared"): user/session/system context memory managed at Core level.
//! Tier B ("domain"): expert-owned domain memory, isolated by component/domain.
//! Tier C ("eval"): evaluation & learning records, isolated from Tier A/B recall.
//!
//! Search is hybrid: BM25 keyword scores plus, when the caller supplies sentence vectors
//! (from the text-encoder Expert), cosine similarity computed strictly over the filtered
//! scope slice so cross-user, cross-session, cross-edition, and cross-domain records
//! neither leak nor distort relevance scores.

use crate::error::{err, ErrorCode, Result};
use crate::text;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

fn default_tier() -> String {
    "shared".into()
}

fn default_edition() -> String {
    "universal".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryScope {
    /// "shared" (Tier A), "domain" (Tier B), or "eval" (Tier C).
    #[serde(default = "default_tier")]
    pub tier: String,
    /// Edition identifier ("universal", "terraflow", ...).
    #[serde(default = "default_edition")]
    pub edition: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

impl Default for MemoryScope {
    fn default() -> Self {
        MemoryScope {
            tier: default_tier(),
            edition: default_edition(),
            tenant_id: None,
            user_id: None,
            session_id: None,
            domain: None,
            component: None,
        }
    }
}

impl MemoryScope {
    pub fn for_edition(edition: impl Into<String>) -> Self {
        MemoryScope { edition: edition.into(), ..Self::default() }
    }

    fn normalized(mut self, default_ed: &str) -> Self {
        if self.tier.trim().is_empty() {
            self.tier = default_tier();
        }
        if self.edition.trim().is_empty() {
            self.edition = default_ed.to_string();
        }
        let clean_opt = |o: Option<String>| o.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        self.tenant_id = clean_opt(self.tenant_id);
        self.user_id = clean_opt(self.user_id);
        self.session_id = clean_opt(self.session_id);
        self.domain = clean_opt(self.domain);
        self.component = clean_opt(self.component);
        self
    }

    fn from_value(v: &Value, default_ed: &str) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(|x| x.to_string());
        MemoryScope {
            tier: s("tier").unwrap_or_else(default_tier),
            edition: s("edition").unwrap_or_else(|| default_ed.to_string()),
            tenant_id: s("tenant_id"),
            user_id: s("user_id"),
            session_id: s("session_id"),
            domain: s("domain"),
            component: s("component"),
        }
        .normalized(default_ed)
    }
}

#[derive(Debug, Clone, Default)]
pub struct MemoryFilter {
    /// Defaults to `"shared"` when `None`.
    pub tier: Option<String>,
    pub edition: Option<String>,
    pub tenant_id: Option<String>,
    pub user_id: Option<String>,
    pub session_id: Option<String>,
    pub domain: Option<String>,
    pub component: Option<String>,
}

impl MemoryFilter {
    pub fn matches(&self, s: &MemoryScope) -> bool {
        let want_tier = self.tier.as_deref().unwrap_or("shared");
        if s.tier != want_tier {
            return false;
        }
        if let Some(ed) = &self.edition {
            if &s.edition != ed {
                return false;
            }
        }
        if self.tenant_id.as_deref() != s.tenant_id.as_deref() {
            return false;
        }
        if self.user_id.as_deref() != s.user_id.as_deref() {
            return false;
        }
        if self.session_id.as_deref() != s.session_id.as_deref() {
            return false;
        }
        if self.domain.is_some() && self.domain.as_deref() != s.domain.as_deref() {
            return false;
        }
        if let Some(comp) = &self.component {
            if s.component.as_deref() != Some(comp.as_str()) {
                return false;
            }
        } else if s.tier == "domain" && s.component.is_some() {
            return false;
        }
        true
    }
}

pub trait MemoryProvider: Send + Sync {
    /// Store a note in the provider's default shared scope.
    fn add(&self, text: &str, source: &str, vec: Option<&[f32]>) -> Result<Value>;
    /// Top-k notes matching the default scope; `qvec` is the query embedding when available.
    fn search(&self, query: &str, k: usize, qvec: Option<&[f32]>) -> Result<Vec<Value>>;
    fn add_scoped(&self, text: &str, source: &str, vec: Option<&[f32]>, scope: MemoryScope) -> Result<Value> {
        let _ = scope;
        self.add(text, source, vec)
    }
    fn search_scoped(&self, query: &str, k: usize, qvec: Option<&[f32]>, filter: &MemoryFilter) -> Result<Vec<Value>> {
        let _ = filter;
        self.search(query, k, qvec)
    }
    fn delete(&self, id: u64) -> Result<bool> {
        let _ = id;
        err(ErrorCode::Internal, "delete is not supported by this memory provider")
    }
    fn update(&self, id: u64, text: &str, vec: Option<&[f32]>) -> Result<Value> {
        let _ = (id, text, vec);
        err(ErrorCode::Internal, "update is not supported by this memory provider")
    }
    fn compact(&self) -> Result<Value> {
        Ok(json!({"compacted": false}))
    }
    fn count(&self) -> Result<usize>;
    fn describe(&self) -> Value;
}

/// Weight of meaning vs. keywords when both are available.
const SEMANTIC_WEIGHT: f64 = 0.7;
const MIN_COSINE: f64 = 0.30;
const MEANING_MARGIN: f64 = 0.08;

#[derive(Clone)]
struct DocRecord {
    id: u64,
    text: String,
    norm_text: String,
    source: String,
    created: String,
    scope: MemoryScope,
    vec: Option<Vec<f32>>,
    tf: HashMap<String, u32>,
    len: u32,
}

#[derive(Default)]
struct Index {
    docs: Vec<DocRecord>,
    by_id: HashMap<u64, usize>,
    postings: HashMap<String, Vec<(usize, u32)>>,
    max_id: u64,
}

fn unit(v: &[f32]) -> Option<Vec<f32>> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (n > 1e-12 && v.iter().all(|x| x.is_finite())).then(|| v.iter().map(|x| x / n).collect())
}

fn round_vec_json(v: &[f32]) -> Value {
    json!(v.iter().map(|&x| ((x as f64) * 1e5).round() / 1e5).collect::<Vec<f64>>())
}

fn parse_vec(v: &Value) -> Option<Vec<f32>> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect::<Vec<f32>>())
        .and_then(|v| unit(&v))
}

fn tokenize_tf(text_: &str) -> (String, HashMap<String, u32>, u32) {
    let norm = text::normalize(text_);
    let mut tf: HashMap<String, u32> = HashMap::new();
    for w in text::words(&norm) {
        *tf.entry(w.to_string()).or_default() += 1;
    }
    let len = tf.values().sum();
    (norm, tf, len)
}

impl Index {
    fn rebuild(&mut self) {
        self.by_id.clear();
        self.postings.clear();
        for (idx, doc) in self.docs.iter().enumerate() {
            self.by_id.insert(doc.id, idx);
            for (t, &n) in &doc.tf {
                self.postings.entry(t.clone()).or_default().push((idx, n));
            }
        }
    }

    fn insert(&mut self, id: u64, text_: String, source: String, created: String, scope: MemoryScope, vec: Option<Vec<f32>>) {
        self.max_id = self.max_id.max(id);
        let (norm_text, tf, len) = tokenize_tf(&text_);
        let unit_vec = vec.and_then(|v| unit(&v));
        if let Some(&idx) = self.by_id.get(&id) {
            self.docs[idx] = DocRecord { id, text: text_, norm_text, source, created, scope, vec: unit_vec, tf, len };
            self.rebuild();
            return;
        }
        let idx = self.docs.len();
        for (t, &n) in &tf {
            self.postings.entry(t.clone()).or_default().push((idx, n));
        }
        self.by_id.insert(id, idx);
        self.docs.push(DocRecord { id, text: text_, norm_text, source, created, scope, vec: unit_vec, tf, len });
    }

    fn update(&mut self, id: u64, text_: String, vec: Option<Vec<f32>>) -> bool {
        self.max_id = self.max_id.max(id);
        let Some(&idx) = self.by_id.get(&id) else { return false };
        let (norm_text, tf, len) = tokenize_tf(&text_);
        self.docs[idx].text = text_;
        self.docs[idx].norm_text = norm_text;
        self.docs[idx].tf = tf;
        self.docs[idx].len = len;
        if let Some(v) = vec.and_then(|vv| unit(&vv)) {
            self.docs[idx].vec = Some(v);
        }
        self.rebuild();
        true
    }

    fn delete(&mut self, id: u64) -> bool {
        self.max_id = self.max_id.max(id);
        let Some(idx) = self.by_id.remove(&id) else { return false };
        self.docs.remove(idx);
        self.rebuild();
        true
    }

    fn find_duplicate(&self, norm_text: &str, scope: &MemoryScope) -> Option<&DocRecord> {
        self.docs.iter().find(|d| d.norm_text == norm_text && &d.scope == scope)
    }

    /// BM25 over only the active docs in `allowed` so unscoped/other-tenant documents do not
    /// skew IDF or document lengths.
    fn bm25_filtered(&self, query: &str, allowed: &HashSet<usize>) -> (HashMap<usize, f64>, f64) {
        let n = allowed.len() as f64;
        let mut scores: HashMap<usize, f64> = HashMap::new();
        if n == 0.0 {
            return (scores, 1.0);
        }
        let avg = allowed.iter().map(|&d| self.docs[d].len as f64).sum::<f64>() / n;
        let norm = text::normalize(query);
        let mut terms: Vec<&str> = text::words(&norm);
        terms.sort_unstable();
        terms.dedup();
        let idf = |df: f64| ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
        let mut ideal = 0.0;
        for t in terms {
            let Some(list) = self.postings.get(t) else { continue };
            let filtered_list: Vec<(usize, u32)> = list.iter().copied().filter(|(d, _)| allowed.contains(d)).collect();
            if filtered_list.is_empty() {
                continue;
            }
            let df = filtered_list.len() as f64;
            let term_idf = idf(df);
            ideal += term_idf;
            for (d, tf) in filtered_list {
                let tf = tf as f64;
                let len = self.docs[d].len as f64;
                *scores.entry(d).or_default() += term_idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * len / avg.max(1.0)));
            }
        }
        (scores, ideal.max(1e-9))
    }

    /// Returns (doc idx, combined score, keyword part, cosine) best first over `filter`.
    fn search_filtered(&self, query: &str, k: usize, qvec: Option<&[f32]>, filter: &MemoryFilter) -> Vec<(usize, f64, f64, Option<f64>)> {
        let allowed_vec: Vec<usize> = (0..self.docs.len()).filter(|&d| filter.matches(&self.docs[d].scope)).collect();
        if allowed_vec.is_empty() || k == 0 {
            return Vec::new();
        }
        let allowed: HashSet<usize> = allowed_vec.iter().copied().collect();
        let (kw, ideal) = self.bm25_filtered(query, &allowed);
        let q = qvec.and_then(unit);
        let mut cosines: HashMap<usize, Option<f64>> = HashMap::with_capacity(allowed_vec.len());
        let mut best_cos = f64::NEG_INFINITY;
        for &d in &allowed_vec {
            let cos = match (&q, &self.docs[d].vec) {
                (Some(qv), Some(dv)) => {
                    let c = qv.iter().zip(dv).map(|(a, b)| (*a * *b) as f64).sum::<f64>();
                    if c > best_cos {
                        best_cos = c;
                    }
                    Some(c)
                }
                _ => None,
            };
            cosines.insert(d, cos);
        }
        let mut out = Vec::new();
        for d in allowed_vec {
            let kwn = kw.get(&d).map_or(0.0, |s| (s / ideal).min(1.0));
            let cos = cosines.get(&d).copied().flatten();
            let score = match cos {
                Some(c) => SEMANTIC_WEIGHT * c.max(0.0) + (1.0 - SEMANTIC_WEIGHT) * kwn,
                None => kwn,
            };
            let related = match cos {
                Some(c) => (c >= MIN_COSINE && c >= best_cos - MEANING_MARGIN) || kwn >= 0.5,
                None => kwn > 0.0,
            };
            if related {
                out.push((d, score, kwn, cos));
            }
        }
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        out.truncate(k);
        out
    }
}

struct LoadedIndex {
    idx: Index,
    stamp: Option<(u64, Option<SystemTime>)>,
}

pub struct FileMemory {
    path: PathBuf,
    default_edition: String,
    index: Mutex<Option<LoadedIndex>>,
}

fn file_stamp(path: &PathBuf) -> Option<(u64, Option<SystemTime>)> {
    std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

impl FileMemory {
    pub fn new(path: PathBuf) -> FileMemory {
        Self::for_edition(path, default_edition())
    }

    pub fn for_edition(path: PathBuf, edition: impl Into<String>) -> FileMemory {
        FileMemory {
            path,
            default_edition: edition.into(),
            index: Mutex::new(None),
        }
    }

    fn load_from_disk(&self) -> Result<LoadedIndex> {
        let mut idx = Index::default();
        let stamp = file_stamp(&self.path);
        if let Ok(file) = std::fs::File::open(&self.path) {
            let mut reader = BufReader::new(file);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) => break,
                    Ok(_) => {
                        // Lossy UTF-8 decoding tolerates torn multi-byte tail writes after crashes.
                        let line = String::from_utf8_lossy(&buf);
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
                        match v.get("op").and_then(Value::as_str) {
                            Some("delete") => {
                                if let Some(id) = v["id"].as_u64() {
                                    idx.delete(id);
                                }
                            }
                            Some("update") => {
                                if let (Some(id), Some(t)) = (v["id"].as_u64(), v["text"].as_str()) {
                                    let vec = parse_vec(&v["vec"]);
                                    idx.update(id, t.to_string(), vec);
                                }
                            }
                            _ => {
                                if let (Some(id), Some(t)) = (v["id"].as_u64(), v["text"].as_str()) {
                                    let scope = MemoryScope::from_value(&v, &self.default_edition);
                                    let source = v["source"].as_str().unwrap_or("unknown").to_string();
                                    let created = v["created"].as_str().unwrap_or("").to_string();
                                    let vec = parse_vec(&v["vec"]);
                                    idx.insert(id, t.to_string(), source, created, scope, vec);
                                }
                            }
                        }
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(LoadedIndex { idx, stamp })
    }

    fn with_index<T>(&self, f: impl FnOnce(&mut LoadedIndex) -> T) -> Result<T> {
        let mut guard = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let disk_stamp = file_stamp(&self.path);
        let needs_reload = match &*guard {
            None => true,
            Some(loaded) => loaded.stamp != disk_stamp,
        };
        if needs_reload {
            *guard = Some(self.load_from_disk()?);
        }
        Ok(f(guard.as_mut().unwrap()))
    }

    fn open_append_newline_safe(&self) -> Result<std::fs::File> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if let Ok(meta) = std::fs::metadata(&self.path) {
            if meta.len() > 0 {
                let mut check = std::fs::OpenOptions::new().read(true).write(true).open(&self.path)?;
                check.seek(SeekFrom::End(-1))?;
                let mut last = [0u8; 1];
                if check.read_exact(&mut last).is_ok() && last[0] != b'\n' {
                    check.seek(SeekFrom::End(0))?;
                    check.write_all(b"\n")?;
                    check.flush()?;
                }
            }
        }
        Ok(std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?)
    }
}

fn now_iso() -> String {
    let s = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = (s / 86400) as i64;
    let rem = s % 86400;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn doc_to_record(doc: &DocRecord) -> Value {
    let mut rec = json!({
        "id": doc.id,
        "text": doc.text,
        "source": doc.source,
        "created": doc.created,
        "tier": doc.scope.tier,
        "edition": doc.scope.edition,
    });
    if let Some(t) = &doc.scope.tenant_id { rec["tenant_id"] = json!(t); }
    if let Some(u) = &doc.scope.user_id { rec["user_id"] = json!(u); }
    if let Some(s) = &doc.scope.session_id { rec["session_id"] = json!(s); }
    if let Some(d) = &doc.scope.domain { rec["domain"] = json!(d); }
    if let Some(c) = &doc.scope.component { rec["component"] = json!(c); }
    if let Some(v) = &doc.vec {
        rec["vec"] = round_vec_json(v);
    }
    rec
}

impl MemoryProvider for FileMemory {
    fn add(&self, text_: &str, source: &str, vec: Option<&[f32]>) -> Result<Value> {
        self.add_scoped(text_, source, vec, MemoryScope::for_edition(&self.default_edition))
    }

    fn search(&self, query: &str, k: usize, qvec: Option<&[f32]>) -> Result<Vec<Value>> {
        let filter = MemoryFilter {
            tier: Some(default_tier()),
            edition: Some(self.default_edition.clone()),
            ..Default::default()
        };
        self.search_scoped(query, k, qvec, &filter)
    }

    fn add_scoped(&self, text_: &str, source: &str, vec: Option<&[f32]>, scope: MemoryScope) -> Result<Value> {
        let text_ = text_.trim();
        if text_.is_empty() {
            return err(ErrorCode::InvalidInput, "nothing to remember");
        }
        let scope = scope.normalized(&self.default_edition);
        let norm_text = text::normalize(text_);
        let unit_vec = vec.and_then(unit);
        self.with_index(|loaded| -> Result<Value> {
            if let Some(existing) = loaded.idx.find_duplicate(&norm_text, &scope).cloned() {
                if existing.vec.is_some() || unit_vec.is_none() {
                    return Ok(json!({
                        "id": existing.id,
                        "text": existing.text,
                        "source": existing.source,
                        "created": existing.created,
                        "tier": existing.scope.tier,
                        "edition": existing.scope.edition,
                        "semantic": existing.vec.is_some(),
                        "deduplicated": true,
                    }));
                }
                let mut f = self.open_append_newline_safe()?;
                let mut rec = json!({"op": "update", "id": existing.id, "text": text_, "updated": now_iso()});
                if let Some(v) = &unit_vec {
                    rec["vec"] = round_vec_json(v);
                }
                writeln!(f, "{}", serde_json::to_string(&rec)?)?;
                f.flush()?;
                loaded.idx.update(existing.id, text_.to_string(), unit_vec.clone());
                loaded.stamp = file_stamp(&self.path);
                return Ok(json!({
                    "id": existing.id,
                    "text": text_,
                    "source": existing.source,
                    "created": existing.created,
                    "tier": existing.scope.tier,
                    "edition": existing.scope.edition,
                    "semantic": unit_vec.is_some(),
                    "deduplicated": true,
                }));
            }
            let id = loaded.idx.max_id + 1;
            let created = now_iso();
            let doc = DocRecord {
                id,
                text: text_.to_string(),
                norm_text,
                source: source.to_string(),
                created: created.clone(),
                scope: scope.clone(),
                vec: unit_vec.clone(),
                tf: HashMap::new(),
                len: 0,
            };
            let rec = doc_to_record(&doc);
            let mut f = self.open_append_newline_safe()?;
            writeln!(f, "{}", serde_json::to_string(&rec)?)?;
            f.flush()?;
            loaded.idx.insert(id, text_.to_string(), source.to_string(), created.clone(), scope.clone(), unit_vec.clone());
            loaded.stamp = file_stamp(&self.path);
            Ok(json!({
                "id": id,
                "text": text_,
                "source": source,
                "created": created,
                "tier": scope.tier,
                "edition": scope.edition,
                "semantic": unit_vec.is_some(),
            }))
        })?
    }

    fn search_scoped(&self, query: &str, k: usize, qvec: Option<&[f32]>, filter: &MemoryFilter) -> Result<Vec<Value>> {
        self.with_index(|loaded| {
            loaded
                .idx
                .search_filtered(query, k, qvec, filter)
                .into_iter()
                .map(|(d, score, kw, cos)| {
                    let doc = &loaded.idx.docs[d];
                    let mut hit = json!({
                        "id": doc.id,
                        "text": doc.text,
                        "source": doc.source,
                        "created": doc.created,
                        "tier": doc.scope.tier,
                        "edition": doc.scope.edition,
                        "score": (score * 1000.0).round() / 1000.0,
                        "keyword": (kw * 1000.0).round() / 1000.0,
                        "meaning": cos.map(|c| (c * 1000.0).round() / 1000.0),
                    });
                    if let Some(u) = &doc.scope.user_id { hit["user_id"] = json!(u); }
                    if let Some(s) = &doc.scope.session_id { hit["session_id"] = json!(s); }
                    if let Some(dom) = &doc.scope.domain { hit["domain"] = json!(dom); }
                    if let Some(comp) = &doc.scope.component { hit["component"] = json!(comp); }
                    hit
                })
                .collect()
        })
    }

    fn delete(&self, id: u64) -> Result<bool> {
        self.with_index(|loaded| -> Result<bool> {
            if !loaded.idx.by_id.contains_key(&id) {
                return Ok(false);
            }
            let mut f = self.open_append_newline_safe()?;
            writeln!(f, "{}", json!({"op": "delete", "id": id, "at": now_iso()}))?;
            f.flush()?;
            loaded.idx.delete(id);
            loaded.stamp = file_stamp(&self.path);
            Ok(true)
        })?
    }

    fn update(&self, id: u64, text_: &str, vec: Option<&[f32]>) -> Result<Value> {
        let text_ = text_.trim();
        if text_.is_empty() {
            return err(ErrorCode::InvalidInput, "updated text cannot be empty");
        }
        let unit_vec = vec.and_then(unit);
        self.with_index(|loaded| -> Result<Value> {
            if !loaded.idx.by_id.contains_key(&id) {
                return err(ErrorCode::NotFound, format!("memory note {id} not found"));
            }
            let updated = now_iso();
            let mut rec = json!({"op": "update", "id": id, "text": text_, "updated": updated});
            if let Some(v) = &unit_vec {
                rec["vec"] = round_vec_json(v);
            }
            let mut f = self.open_append_newline_safe()?;
            writeln!(f, "{}", serde_json::to_string(&rec)?)?;
            f.flush()?;
            loaded.idx.update(id, text_.to_string(), unit_vec.clone());
            loaded.stamp = file_stamp(&self.path);
            let doc = &loaded.idx.docs[loaded.idx.by_id[&id]];
            Ok(json!({
                "id": doc.id,
                "text": doc.text,
                "source": doc.source,
                "created": doc.created,
                "updated": updated,
                "semantic": doc.vec.is_some(),
            }))
        })?
    }

    fn compact(&self) -> Result<Value> {
        self.with_index(|loaded| -> Result<Value> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let bak = self.path.with_extension("jsonl.bak");
            if self.path.exists() {
                std::fs::copy(&self.path, &bak)?;
            }
            let tmp = self.path.with_extension("jsonl.tmp");
            {
                let mut f = std::fs::File::create(&tmp)?;
                for doc in &loaded.idx.docs {
                    writeln!(f, "{}", serde_json::to_string(&doc_to_record(doc))?)?;
                }
                f.flush()?;
                f.sync_all()?;
            }
            std::fs::rename(&tmp, &self.path)?;
            loaded.stamp = file_stamp(&self.path);
            Ok(json!({
                "compacted": true,
                "records": loaded.idx.docs.len(),
                "backup": bak,
            }))
        })?
    }

    fn count(&self) -> Result<usize> {
        self.with_index(|loaded| loaded.idx.docs.len())
    }

    fn describe(&self) -> Value {
        let guard = self.index.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "provider": "file-jsonl-hybrid (bm25 + embeddings)",
            "path": self.path,
            "edition": self.default_edition,
            "indexed": guard.is_some(),
            "notes_with_vectors": guard.as_ref().map(|i| i.idx.docs.iter().filter(|d| d.vec.is_some()).count()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("aurioun-mem-{name}-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("jsonl.bak"));
        let _ = std::fs::remove_file(p.with_extension("jsonl.tmp"));
        p
    }

    #[test]
    fn keyword_search_and_persistence() {
        let p = tmp("persist");
        let m = FileMemory::new(p.clone());
        m.add("The client Ahmed wants a villa in Oran", "test", None).unwrap();
        m.add("شقة في قسنطينة بسعر 900 مليون", "test", None).unwrap();
        m.add("Meeting about the Ghardaia land on Monday", "test", None).unwrap();
        let top = m.search("villa oran", 2, None).unwrap();
        assert_eq!(top[0]["id"], 1);
        assert_eq!(top[0]["source"], "test");
        assert_eq!(m.search("شقة قسنطينة", 1, None).unwrap()[0]["id"], 2);
        assert!(m.search("nothing matches zzz", 3, None).unwrap().is_empty());
        let again = FileMemory::new(p.clone());
        assert_eq!(again.count().unwrap(), 3);
        assert_eq!(again.add("fourth", "t", None).unwrap()["id"], 4);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn vectors_find_notes_without_shared_words_and_survive_reload() {
        let p = tmp("vec");
        let m = FileMemory::new(p.clone());
        m.add("المالك يقبل الدفع بالتقسيط", "t", Some(&[0.9, 0.1, 0.0])).unwrap();
        m.add("Meeting on Monday", "t", Some(&[0.0, 0.1, 0.9])).unwrap();
        m.add("old note without vector", "t", None).unwrap();
        let hits = m.search("installments accepted by owner", 3, Some(&[1.0, 0.0, 0.0])).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0]["id"], 1);
        assert!(hits[0]["meaning"].as_f64().unwrap() > 0.9);
        let reloaded = FileMemory::new(p.clone());
        assert_eq!(reloaded.search("x", 1, Some(&[1.0, 0.0, 0.0])).unwrap()[0]["id"], 1);
        assert_eq!(m.add("bad vector", "t", Some(&[f32::NAN, 0.0, 0.0])).unwrap()["semantic"], false);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn by_meaning_only_the_best_and_near_ties_are_returned() {
        let p = tmp("margin");
        let m = FileMemory::new(p.clone());
        let unit = |c: f32| [c, (1.0 - c * c).sqrt(), 0.0];
        m.add("right note", "t", Some(&unit(0.78))).unwrap();
        m.add("noise a", "t", Some(&unit(0.44))).unwrap();
        m.add("near tie", "t", Some(&unit(0.73))).unwrap();
        let hits = m.search("zzz", 5, Some(&[1.0, 0.0, 0.0])).unwrap();
        let ids: Vec<u64> = hits.iter().map(|h| h["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, vec![1, 3]);
        let weak = FileMemory::new(tmp("weak"));
        weak.add("cross-language match", "t", Some(&unit(0.36))).unwrap();
        weak.add("other", "t", Some(&unit(0.26))).unwrap();
        assert_eq!(weak.search("zzz", 5, Some(&[1.0, 0.0, 0.0])).unwrap().len(), 1);
        let none = FileMemory::new(tmp("none"));
        none.add("unrelated", "t", Some(&unit(0.14))).unwrap();
        assert!(none.search("zzz", 5, Some(&[1.0, 0.0, 0.0])).unwrap().is_empty());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn torn_utf8_and_missing_newline_recover_cleanly() {
        let p = tmp("torn-utf8");
        let mut bytes = b"{\"id\":1,\"text\":\"ok line\",\"source\":\"s\",\"created\":\"x\"}\n".to_vec();
        // Append an incomplete JSON record ending mid-2-byte UTF-8 sequence (0xD8 without trailing byte) and NO trailing \n.
        bytes.extend_from_slice(b"{\"id\":2,\"text\":\"\xd8");
        std::fs::write(&p, bytes).unwrap();
        let m = FileMemory::new(p.clone());
        assert_eq!(m.count().unwrap(), 1);
        let added = m.add("survived crash recovery", "test", None).unwrap();
        assert_eq!(added["id"], 2);
        let m2 = FileMemory::new(p.clone());
        assert_eq!(m2.count().unwrap(), 2);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn delete_update_compact_and_dedup_persist() {
        let p = tmp("compact");
        let m = FileMemory::new(p.clone());
        let r1 = m.add("villa in oran", "api", None).unwrap();
        let dup = m.add("villa   in   oran", "api", None).unwrap();
        assert_eq!(dup["id"], r1["id"]);
        assert_eq!(dup["deduplicated"], true);
        let r2 = m.add("apartment in algiers", "api", None).unwrap();
        assert!(m.update(r2["id"].as_u64().unwrap(), "penthouse in algiers", None).is_ok());
        assert!(m.delete(r1["id"].as_u64().unwrap()).unwrap());
        assert_eq!(m.count().unwrap(), 1);
        assert!(m.search("villa", 5, None).unwrap().is_empty());
        assert_eq!(m.search("penthouse", 5, None).unwrap()[0]["id"], r2["id"]);

        let cmp = m.compact().unwrap();
        assert_eq!(cmp["compacted"], true);
        assert_eq!(cmp["records"], 1);
        assert!(p.with_extension("jsonl.bak").is_file());

        let m2 = FileMemory::new(p.clone());
        assert_eq!(m2.count().unwrap(), 1);
        let r3 = m2.add("new note", "api", None).unwrap();
        assert!(r3["id"].as_u64().unwrap() > r2["id"].as_u64().unwrap());
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("jsonl.bak"));
    }

    #[test]
    fn concurrent_instances_refresh_mtime_without_id_collision() {
        let p = tmp("sync");
        let m1 = FileMemory::new(p.clone());
        let m2 = FileMemory::new(p.clone());
        assert_eq!(m1.add("first note", "a", None).unwrap()["id"], 1);
        assert_eq!(m2.add("second note", "b", None).unwrap()["id"], 2);
        assert_eq!(m1.count().unwrap(), 2);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn scoped_isolation_across_user_session_edition_and_tier() {
        let p = tmp("scope");
        let m = FileMemory::new(p.clone());
        let s_alice = MemoryScope { user_id: Some("alice".into()), session_id: Some("s1".into()), edition: "terraflow".into(), ..Default::default() };
        let s_bob = MemoryScope { user_id: Some("bob".into()), session_id: Some("s2".into()), edition: "terraflow".into(), ..Default::default() };
        let s_dom = MemoryScope { tier: "domain".into(), edition: "terraflow".into(), domain: Some("finance".into()), component: Some("finance".into()), ..Default::default() };
        m.add_scoped("alice secret budget 500M", "api", Some(&[0.99, 0.0, 0.0]), s_alice).unwrap();
        m.add_scoped("bob secret budget 900M", "api", Some(&[0.5, 0.5, 0.0]), s_bob).unwrap();
        m.add_scoped("private finance margin 18%", "finance", None, s_dom).unwrap();

        let f_alice = MemoryFilter { tier: Some("shared".into()), edition: Some("terraflow".into()), user_id: Some("alice".into()), session_id: Some("s1".into()), ..Default::default() };
        let f_bob = MemoryFilter { tier: Some("shared".into()), edition: Some("terraflow".into()), user_id: Some("bob".into()), session_id: Some("s2".into()), ..Default::default() };
        let f_wrong_sess = MemoryFilter { tier: Some("shared".into()), edition: Some("terraflow".into()), user_id: Some("alice".into()), session_id: Some("other".into()), ..Default::default() };
        let f_wrong_ed = MemoryFilter { tier: Some("shared".into()), edition: Some("universal".into()), user_id: Some("alice".into()), session_id: Some("s1".into()), ..Default::default() };

        assert_eq!(m.search_scoped("secret budget", 5, Some(&[1.0, 0.0, 0.0]), &f_alice).unwrap().len(), 1);
        assert_eq!(m.search_scoped("alice", 5, None, &f_bob).unwrap().len(), 0);
        assert_eq!(m.search_scoped("alice", 5, None, &f_wrong_sess).unwrap().len(), 0);
        assert_eq!(m.search_scoped("alice", 5, None, &f_wrong_ed).unwrap().len(), 0);
        // Tier B domain memory never leaks into Tier A search
        assert_eq!(m.search_scoped("margin", 5, None, &f_alice).unwrap().len(), 0);
        assert_eq!(m.search("margin", 5, None).unwrap().len(), 0);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn iso_time_shape() {
        let t = now_iso();
        assert_eq!(t.len(), 20);
        assert!(t.starts_with("20") && t.ends_with('Z'));
    }
}
