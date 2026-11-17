//! Memory providers. The Core depends on the `MemoryProvider` trait only; the default
//! provider is an append-only JSON-lines file with an in-RAM inverted index that is built
//! on first use (so an idle Core pays nothing for it).

use crate::error::Result;
use crate::text;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Mutex;

pub trait MemoryProvider: Send + Sync {
    fn add(&self, text: &str, source: &str) -> Result<Value>;
    fn search(&self, query: &str, k: usize) -> Result<Vec<Value>>;
    fn count(&self) -> Result<usize>;
    fn describe(&self) -> Value;
}

#[derive(Default)]
struct Index {
    docs: Vec<(u64, String, String)>, // id, text, created
    postings: HashMap<String, Vec<(usize, u32)>>, // term -> (doc idx, tf)
    lengths: Vec<u32>,
}

impl Index {
    fn insert(&mut self, id: u64, text_: String, created: String) {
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
    }

    /// BM25 (k1 = 1.2, b = 0.75).
    fn search(&self, query: &str, k: usize) -> Vec<(usize, f64)> {
        let n = self.docs.len() as f64;
        if n == 0.0 {
            return Vec::new();
        }
        let avg = self.lengths.iter().map(|&l| l as f64).sum::<f64>() / n;
        let mut scores: HashMap<usize, f64> = HashMap::new();
        let norm = text::normalize(query);
        let mut terms: Vec<&str> = text::words(&norm);
        terms.sort_unstable();
        terms.dedup();
        for t in terms {
            let Some(list) = self.postings.get(t) else { continue };
            let idf = ((n - list.len() as f64 + 0.5) / (list.len() as f64 + 0.5) + 1.0).ln();
            for &(d, tf) in list {
                let tf = tf as f64;
                let len = self.lengths[d] as f64;
                *scores.entry(d).or_default() += idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * len / avg.max(1.0)));
            }
        }
        let mut v: Vec<(usize, f64)> = scores.into_iter().collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(k);
        v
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
                            idx.insert(id, t.to_string(), v["created"].as_str().unwrap_or("").to_string());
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
    fn add(&self, text_: &str, source: &str) -> Result<Value> {
        let text_ = text_.trim();
        if text_.is_empty() {
            return Err(crate::CoreError::new(crate::ErrorCode::InvalidInput, "nothing to remember"));
        }
        self.with_index(|idx| -> Result<Value> {
            let id = idx.docs.last().map_or(1, |d| d.0 + 1);
            let created = now_iso();
            let rec = json!({"id": id, "text": text_, "source": source, "created": created});
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
            writeln!(f, "{}", serde_json::to_string(&rec)?)?;
            f.flush()?;
            idx.insert(id, text_.to_string(), created);
            Ok(rec)
        })?
    }

    fn search(&self, query: &str, k: usize) -> Result<Vec<Value>> {
        self.with_index(|idx| {
            idx.search(query, k)
                .into_iter()
                .map(|(d, score)| {
                    let (id, t, created) = &idx.docs[d];
                    json!({"id": id, "text": t, "created": created, "score": (score * 1000.0).round() / 1000.0})
                })
                .collect()
        })
    }

    fn count(&self) -> Result<usize> {
        self.with_index(|idx| idx.docs.len())
    }

    fn describe(&self) -> Value {
        json!({"provider": "file-jsonl-bm25", "path": self.path, "indexed": self.index.lock().unwrap().is_some()})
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
    fn add_search_and_persist() {
        let p = tmp("persist");
        let m = FileMemory::new(p.clone());
        m.add("The client Ahmed wants a villa in Oran", "test").unwrap();
        m.add("شقة في قسنطينة بسعر 900 مليون", "test").unwrap();
        m.add("Meeting about the Ghardaia land on Monday", "test").unwrap();
        let hits = m.search("villa oran", 2).unwrap();
        assert_eq!(hits[0]["id"], 1);
        let hits = m.search("شقة قسنطينة", 1).unwrap();
        assert_eq!(hits[0]["id"], 2);
        assert!(m.search("nothing matches zzz", 3).unwrap().is_empty());
        // a fresh provider reads the same file
        let again = FileMemory::new(p.clone());
        assert_eq!(again.count().unwrap(), 3);
        assert_eq!(again.add("fourth", "t").unwrap()["id"], 4);
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn empty_text_is_rejected_and_torn_lines_skipped() {
        let p = tmp("torn");
        std::fs::write(&p, "{\"id\":1,\"text\":\"ok line\",\"created\":\"x\"}\n{\"id\":2,\"te").unwrap();
        let m = FileMemory::new(p.clone());
        assert_eq!(m.count().unwrap(), 1);
        assert!(m.add("   ", "t").is_err());
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn iso_time_shape() {
        let t = now_iso();
        assert_eq!(t.len(), 20);
        assert!(t.starts_with("20") && t.ends_with('Z'));
    }
}
