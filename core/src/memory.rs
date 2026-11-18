//! Memory providers. The Core depends on the `MemoryProvider` trait only; the default
//! provider is an append-only JSON-lines file with an in-RAM index built on first use (so
//! an idle Core pays nothing for it).
//!
//! Search is hybrid: BM25 keyword scores plus, when the caller supplies sentence vectors
//! (from the text-encoder Expert), cosine similarity. Vectors are what make a note saved
//! in Arabic findable with a French or English question. Without an encoder installed the
//! provider degrades to keyword search; nothing else changes.

use crate::error::Result;
use crate::text;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Mutex;

pub trait MemoryProvider: Send + Sync {
    /// Store a note; `vec` is its sentence embedding when an encoder is available.
    fn add(&self, text: &str, source: &str, vec: Option<&[f32]>) -> Result<Value>;
    /// Top-k notes for `query`; `qvec` is the query embedding when available.
    fn search(&self, query: &str, k: usize, qvec: Option<&[f32]>) -> Result<Vec<Value>>;
    fn count(&self) -> Result<usize>;
    fn describe(&self) -> Value;
}

/// Weight of meaning vs. keywords when both are available.
const SEMANTIC_WEIGHT: f64 = 0.7;
/// Below this cosine a note is not considered related by meaning alone. Cross-language
/// matches are weak (a correct English-to-Arabic match measured 0.36), so the floor is low
/// and noise is removed by `MEANING_MARGIN` instead.
const MIN_COSINE: f64 = 0.30;
/// By meaning, only the best note and those within this distance of it are returned: the
/// right note is usually clearly ahead (0.47 vs 0.30, 0.78 vs 0.44), while a fixed
/// threshold either drops weak cross-language matches or lets same-language noise in.
/// Both values were set on 11 questions x 8 notes (2026-11-18), a small sample.
const MEANING_MARGIN: f64 = 0.08;

#[derive(Default)]
struct Index {
    docs: Vec<(u64, String, String)>,             // id, text, created
    vecs: Vec<Option<Vec<f32>>>,                  // unit-length embedding, if stored
    postings: HashMap<String, Vec<(usize, u32)>>, // term -> (doc idx, tf)
    lengths: Vec<u32>,
}

fn unit(v: &[f32]) -> Option<Vec<f32>> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (n > 1e-12 && v.iter().all(|x| x.is_finite())).then(|| v.iter().map(|x| x / n).collect())
}

impl Index {
    fn insert(&mut self, id: u64, text_: String, created: String, vec: Option<Vec<f32>>) {
        let idx = self.docs.len();
        let norm = text::normalize(&text_);
        let mut tf: HashMap<String, u32> = HashMap::new();
        for w in text::words(&norm) {
            *tf.entry(w.to_string()).or_default() += 1;
        }
        self.lengths.push(tf.values().sum());
        for (t, n) in tf {
            self.postings.entry(t).or_default().push((idx, n));
        }
        self.docs.push((id, text_, created));
        self.vecs.push(vec.and_then(|v| unit(&v)));
    }

    /// BM25 (k1 = 1.2, b = 0.75), plus the score a note would get by containing every
    /// query term once (used to scale keyword scores to [0, 1]: matching only a common
    /// word such as "le" scores low even when it is the best keyword hit).
    fn bm25(&self, query: &str) -> (HashMap<usize, f64>, f64) {
        let n = self.docs.len() as f64;
        let mut scores: HashMap<usize, f64> = HashMap::new();
        if n == 0.0 {
            return (scores, 1.0);
        }
        let avg = self.lengths.iter().map(|&l| l as f64).sum::<f64>() / n;
        let norm = text::normalize(query);
        let mut terms: Vec<&str> = text::words(&norm);
        terms.sort_unstable();
        terms.dedup();
        let idf = |df: f64| ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
        let ideal: f64 = terms.iter().map(|t| idf(self.postings.get(*t).map_or(0.0, |l| l.len() as f64))).sum();
        for t in terms {
            let Some(list) = self.postings.get(t) else { continue };
            let idf = idf(list.len() as f64);
            for &(d, tf) in list {
                let tf = tf as f64;
                let len = self.lengths[d] as f64;
                *scores.entry(d).or_default() += idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * len / avg.max(1.0)));
            }
        }
        (scores, ideal.max(1e-9))
    }

    /// Returns (doc idx, combined score, keyword part, cosine) best first.
    fn search(&self, query: &str, k: usize, qvec: Option<&[f32]>) -> Vec<(usize, f64, f64, Option<f64>)> {
        let (kw, ideal) = self.bm25(query);
        let q = qvec.and_then(unit);
        let cosines: Vec<Option<f64>> = self
            .vecs
            .iter()
            .map(|v| match (&q, v) {
                (Some(q), Some(v)) => Some(q.iter().zip(v).map(|(a, b)| (a * b) as f64).sum::<f64>()),
                _ => None,
            })
            .collect();
        let best_cos = cosines.iter().flatten().cloned().fold(f64::NEG_INFINITY, f64::max);
        let mut out = Vec::new();
        for d in 0..self.docs.len() {
            let kwn = kw.get(&d).map_or(0.0, |s| (s / ideal).min(1.0)); // share of the query matched
            let cos = cosines[d];
            let score = match cos {
                Some(c) => SEMANTIC_WEIGHT * c.max(0.0) + (1.0 - SEMANTIC_WEIGHT) * kwn,
                None => kwn,
            };
            // With vectors, a stray shared word is not enough: the meaning must be close, or
            // most of the query must match literally (names, numbers, places).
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

pub struct FileMemory {
    path: PathBuf,
    index: Mutex<Option<Index>>,
}

impl FileMemory {
    pub fn new(path: PathBuf) -> FileMemory {
        FileMemory { path, index: Mutex::new(None) }
    }

    fn with_index<T>(&self, f: impl FnOnce(&mut Index) -> T) -> Result<T> {
        let mut guard = self.index.lock().unwrap();
        if guard.is_none() {
            let mut idx = Index::default();
            if let Ok(file) = std::fs::File::open(&self.path) {
                for line in BufReader::new(file).lines() {
                    let line = line?;
                    // A torn last line (crash mid-write) is skipped rather than fatal.
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        if let (Some(id), Some(t)) = (v["id"].as_u64(), v["text"].as_str()) {
                            let vec = v["vec"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect::<Vec<f32>>());
                            idx.insert(id, t.to_string(), v["created"].as_str().unwrap_or("").to_string(), vec);
                        }
                    }
                }
            }
            *guard = Some(idx);
        }
        Ok(f(guard.as_mut().unwrap()))
    }
}

fn now_iso() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // civil-from-days (Howard Hinnant), UTC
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

impl MemoryProvider for FileMemory {
    fn add(&self, text_: &str, source: &str, vec: Option<&[f32]>) -> Result<Value> {
        let text_ = text_.trim();
        if text_.is_empty() {
            return Err(crate::CoreError::new(crate::ErrorCode::InvalidInput, "nothing to remember"));
        }
        self.with_index(|idx| -> Result<Value> {
            let id = idx.docs.last().map_or(1, |d| d.0 + 1);
            let created = now_iso();
            let mut rec = json!({"id": id, "text": text_, "source": source, "created": created});
            let unit_vec = vec.and_then(unit);
            if let Some(v) = &unit_vec {
                rec["vec"] = json!(v.iter().map(|x| (x * 1e5).round() / 1e5).collect::<Vec<f32>>());
            }
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
            writeln!(f, "{}", serde_json::to_string(&rec)?)?;
            f.flush()?;
            idx.insert(id, text_.to_string(), created.clone(), unit_vec.clone());
            Ok(json!({"id": id, "text": text_, "source": source, "created": created, "semantic": unit_vec.is_some()}))
        })?
    }

    fn search(&self, query: &str, k: usize, qvec: Option<&[f32]>) -> Result<Vec<Value>> {
        self.with_index(|idx| {
            idx.search(query, k, qvec)
                .into_iter()
                .map(|(d, score, kw, cos)| {
                    let (id, t, created) = &idx.docs[d];
                    json!({"id": id, "text": t, "created": created, "score": (score * 1000.0).round() / 1000.0,
                           "keyword": (kw * 1000.0).round() / 1000.0, "meaning": cos.map(|c| (c * 1000.0).round() / 1000.0)})
                })
                .collect()
        })
    }

    fn count(&self) -> Result<usize> {
        self.with_index(|idx| idx.docs.len())
    }

    fn describe(&self) -> Value {
        let guard = self.index.lock().unwrap();
        json!({"provider": "file-jsonl-hybrid (bm25 + embeddings)", "path": self.path, "indexed": guard.is_some(),
               "notes_with_vectors": guard.as_ref().map(|i| i.vecs.iter().filter(|v| v.is_some()).count())})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("aurioun-mem-{name}-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn keyword_search_and_persistence() {
        let p = tmp("persist");
        let m = FileMemory::new(p.clone());
        m.add("The client Ahmed wants a villa in Oran", "test", None).unwrap();
        m.add("شقة في قسنطينة بسعر 900 مليون", "test", None).unwrap();
        m.add("Meeting about the Ghardaia land on Monday", "test", None).unwrap();
        assert_eq!(m.search("villa oran", 2, None).unwrap()[0]["id"], 1);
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
        // toy 3-d "embeddings": the query shares no word with note 1 but points the same way
        m.add("المالك يقبل الدفع بالتقسيط", "t", Some(&[0.9, 0.1, 0.0])).unwrap();
        m.add("Meeting on Monday", "t", Some(&[0.0, 0.1, 0.9])).unwrap();
        m.add("old note without vector", "t", None).unwrap();
        let hits = m.search("installments accepted by owner", 3, Some(&[1.0, 0.0, 0.0])).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0]["id"], 1);
        assert!(hits[0]["meaning"].as_f64().unwrap() > 0.9);
        let reloaded = FileMemory::new(p.clone());
        assert_eq!(reloaded.search("x", 1, Some(&[1.0, 0.0, 0.0])).unwrap()[0]["id"], 1);
        // non-finite or zero vectors are ignored, not stored
        assert_eq!(m.add("bad vector", "t", Some(&[f32::NAN, 0.0, 0.0])).unwrap()["semantic"], false);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn by_meaning_only_the_best_and_near_ties_are_returned() {
        let p = tmp("margin");
        let m = FileMemory::new(p.clone());
        let unit = |c: f32| [c, (1.0 - c * c).sqrt(), 0.0];
        m.add("right note", "t", Some(&unit(0.78))).unwrap(); // cosine 0.78 with the query
        m.add("noise a", "t", Some(&unit(0.44))).unwrap(); // above the floor, far behind
        m.add("near tie", "t", Some(&unit(0.73))).unwrap(); // within the margin
        let hits = m.search("zzz", 5, Some(&[1.0, 0.0, 0.0])).unwrap();
        let ids: Vec<u64> = hits.iter().map(|h| h["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, vec![1, 3]);
        // a weak best match is still returned when it clears the floor...
        let weak = FileMemory::new(tmp("weak"));
        weak.add("cross-language match", "t", Some(&unit(0.36))).unwrap();
        weak.add("other", "t", Some(&unit(0.26))).unwrap();
        assert_eq!(weak.search("zzz", 5, Some(&[1.0, 0.0, 0.0])).unwrap().len(), 1);
        // ...and nothing below it
        let none = FileMemory::new(tmp("none"));
        none.add("unrelated", "t", Some(&unit(0.14))).unwrap();
        assert!(none.search("zzz", 5, Some(&[1.0, 0.0, 0.0])).unwrap().is_empty());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn empty_text_is_rejected_and_torn_lines_skipped() {
        let p = tmp("torn");
        std::fs::write(&p, "{\"id\":1,\"text\":\"ok line\",\"created\":\"x\"}\n{\"id\":2,\"te").unwrap();
        let m = FileMemory::new(p.clone());
        assert_eq!(m.count().unwrap(), 1);
        assert!(m.add("   ", "t", None).is_err());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn iso_time_shape() {
        let t = now_iso();
        assert_eq!(t.len(), 20);
        assert!(t.starts_with("20") && t.ends_with('Z'));
    }
}
