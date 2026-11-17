//! Loads `model.json` + `weights.bin` and runs the wide & deep forward pass:
//!
//! ```text
//! h      = stem_b + sum_j x_j * stem_t[j]            (x is sparse)
//! repeat n_blocks:  h = h + fc2(gelu(fc1(LN(h))))
//! h      = LN_out(h)
//! logits = head_W h + head_b + sum_j x_j * wide_t[j] (per task)
//! probs  = softmax(logits / temperature)
//! ```

use crate::features::{Featurizer, TfidfBlock};
use crate::kernels::{self, Level};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

pub struct Task {
    pub name: String,
    pub labels: Vec<String>,
    pub temperature: f32,
    head_w: (usize, usize),
    head_b: (usize, usize),
    wide_col: usize,
}

struct Block {
    norm_w: (usize, usize),
    norm_b: (usize, usize),
    fc1_w: (usize, usize),
    fc1_b: (usize, usize),
    fc2_w: (usize, usize),
    fc2_b: (usize, usize),
}

pub struct Classifier {
    pub featurizer: Featurizer,
    pub tasks: Vec<Task>,
    pub abstain_threshold: f32,
    pub model_version: String,
    pub level: Level,
    weights: Vec<f32>,
    hidden: usize,
    eps: f32,
    stem_t: (usize, usize),
    stem_b: (usize, usize),
    out_norm_w: (usize, usize),
    out_norm_b: (usize, usize),
    wide_t: (usize, usize),
    wide_cols: usize,
    blocks: Vec<Block>,
}

#[derive(Debug, Clone)]
pub struct Prediction {
    /// Per task: probabilities in label order.
    pub probs: Vec<Vec<f32>>,
}

fn bad(msg: impl Into<String>) -> String {
    msg.into()
}

impl Classifier {
    pub fn load(dir: &Path) -> Result<Classifier, String> {
        let meta: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("model.json")).map_err(|e| format!("model.json: {e}"))?,
        )
        .map_err(|e| format!("model.json: {e}"))?;
        if meta["format"] != "aurioun-listing-classifier/1" {
            return Err(bad("unsupported model format"));
        }
        let wmeta = &meta["weights"];
        if wmeta["dtype"] != "f32le" {
            return Err(bad("weights must be f32le"));
        }
        let nbytes = wmeta["bytes"].as_u64().ok_or("weights.bytes missing")? as usize;
        let mut file = std::fs::File::open(dir.join(wmeta["file"].as_str().unwrap_or("weights.bin"))).map_err(|e| format!("weights: {e}"))?;
        let flen = file.metadata().map_err(|e| e.to_string())?.len() as usize;
        if flen != nbytes || nbytes % 4 != 0 {
            return Err(format!("weights.bin is {flen} bytes, model.json says {nbytes}"));
        }
        // Read straight into the f32 buffer: no second copy of the weights.
        let mut weights = vec![0f32; nbytes / 4];
        {
            // SAFETY: f32 has no invalid bit patterns; the byte view covers exactly the vector.
            let bytes = unsafe { std::slice::from_raw_parts_mut(weights.as_mut_ptr() as *mut u8, nbytes) };
            file.read_exact(bytes).map_err(|e| format!("weights: {e}"))?;
        }
        if cfg!(target_endian = "big") {
            for w in &mut weights {
                *w = f32::from_bits(w.to_bits().swap_bytes());
            }
        }
        let mut table: HashMap<String, (usize, Vec<usize>)> = HashMap::new();
        for t in wmeta["tensors"].as_array().ok_or("tensor table missing")? {
            let name = t["name"].as_str().ok_or("tensor name")?.to_string();
            let shape: Vec<usize> = t["shape"].as_array().ok_or("shape")?.iter().filter_map(|d| d.as_u64().map(|d| d as usize)).collect();
            let off = t["offset"].as_u64().ok_or("offset")? as usize;
            if off % 4 != 0 {
                return Err(format!("{name}: misaligned"));
            }
            table.insert(name, (off / 4, shape));
        }
        let get = |name: &str, want: &[usize]| -> Result<(usize, usize), String> {
            let (start, shape) = table.get(name).ok_or_else(|| format!("tensor {name} missing"))?;
            if shape.as_slice() != want {
                return Err(format!("tensor {name}: shape {shape:?}, expected {want:?}"));
            }
            let len: usize = shape.iter().product();
            if start + len > weights.len() {
                return Err(format!("tensor {name} runs past the end of weights.bin"));
            }
            Ok((*start, len))
        };

        let arch = &meta["architecture"];
        let hidden = arch["hidden"].as_u64().ok_or("hidden")? as usize;
        let n_blocks = arch["n_blocks"].as_u64().ok_or("n_blocks")? as usize;
        let eps = arch["layer_norm_eps"].as_f64().unwrap_or(1e-5) as f32;
        if arch["activation"] != "gelu-erf" || arch["wide"] != true {
            return Err(bad("unsupported architecture variant"));
        }
        let f = &meta["features"];
        let dim = f["dim"].as_u64().ok_or("dim")? as usize;
        let vocab = |v: &Value| -> Result<HashMap<String, u32>, String> {
            v.as_object().ok_or("vocabulary")?.iter().map(|(k, i)| Ok((k.clone(), i.as_u64().ok_or("index")? as u32))).collect()
        };
        let char_vocab = vocab(&f["char"]["vocabulary"])?;
        let word_vocab = vocab(&f["word"]["vocabulary"])?;
        let (cn, wn) = (char_vocab.len(), word_vocab.len());
        let idf = |name: &str, n: usize| get(name, &[n]).map(|(s, l)| weights[s..s + l].to_vec());
        let char_block = TfidfBlock { idf: idf("char_idf", cn)?, vocab: char_vocab, offset: 0 };
        let word_block = TfidfBlock { idf: idf("word_idf", wn)?, vocab: word_vocab, offset: cn as u32 };
        let mut lexical = Vec::new();
        for l in f["lexical"].as_array().ok_or("lexical")? {
            let p = l["pattern"].as_str().ok_or("pattern")?;
            lexical.push(Regex::new(p).map_err(|e| format!("lexical pattern {p}: {e}"))?);
        }
        if cn + wn + lexical.len() != dim {
            return Err(format!("feature blocks sum to {}, model expects {dim}", cn + wn + lexical.len()));
        }
        let range = |v: &Value| (v["ngram_min"].as_u64().unwrap_or(1) as usize, v["ngram_max"].as_u64().unwrap_or(1) as usize);
        let featurizer = Featurizer::new(char_block, word_block, range(&f["char"]), range(&f["word"]), lexical, dim);

        let mut tasks = Vec::new();
        let mut wide_col = 0;
        // `task_order` fixes the head order and the column layout of `wide_t`; object key
        // order cannot be trusted (serde_json sorts keys).
        let order = meta["task_order"].as_array().ok_or("task_order missing")?;
        for name in order.iter().map(|n| n.as_str().ok_or("task name")) {
            let name = &name?.to_string();
            let labels = meta["tasks"].get(name).ok_or_else(|| format!("labels for task {name} missing"))?;
            let labels: Vec<String> = labels.as_array().ok_or("labels")?.iter().filter_map(|l| l.as_str().map(String::from)).collect();
            let k = labels.len();
            tasks.push(Task {
                name: name.clone(),
                temperature: meta["temperatures"][name].as_f64().unwrap_or(1.0) as f32,
                head_w: get(&format!("head.{name}.w"), &[k, hidden])?,
                head_b: get(&format!("head.{name}.b"), &[k])?,
                wide_col,
                labels,
            });
            wide_col += k;
        }
        let mut blocks = Vec::new();
        for i in 0..n_blocks {
            let p = |s: &str| format!("blocks.{i}.{s}");
            blocks.push(Block {
                norm_w: get(&p("norm.weight"), &[hidden])?,
                norm_b: get(&p("norm.bias"), &[hidden])?,
                fc1_w: get(&p("fc1.weight"), &[hidden, hidden])?,
                fc1_b: get(&p("fc1.bias"), &[hidden])?,
                fc2_w: get(&p("fc2.weight"), &[hidden, hidden])?,
                fc2_b: get(&p("fc2.bias"), &[hidden])?,
            });
        }
        Ok(Classifier {
            stem_t: get("stem_t", &[dim, hidden])?,
            stem_b: get("stem_b", &[hidden])?,
            out_norm_w: get("out_norm_w", &[hidden])?,
            out_norm_b: get("out_norm_b", &[hidden])?,
            wide_t: get("wide_t", &[dim, wide_col])?,
            wide_cols: wide_col,
            featurizer,
            tasks,
            abstain_threshold: meta["abstain_threshold"].as_f64().unwrap_or(0.5) as f32,
            model_version: meta["model_version"].as_str().unwrap_or("unknown").to_string(),
            level: Level::detect(),
            weights,
            hidden,
            eps,
            blocks,
        })
    }

    fn w(&self, t: (usize, usize)) -> &[f32] {
        &self.weights[t.0..t.0 + t.1]
    }

    /// Forward pass on a sparse feature vector.
    pub fn forward(&self, x: &[(u32, f32)]) -> Prediction {
        let hdim = self.hidden;
        let mut h = self.w(self.stem_b).to_vec();
        let stem = self.w(self.stem_t);
        for &(j, v) in x {
            let j = j as usize;
            kernels::axpy(self.level, &mut h, v, &stem[j * hdim..(j + 1) * hdim]);
        }
        let mut z = vec![0f32; hdim];
        let mut a = vec![0f32; hdim];
        let mut c = vec![0f32; hdim];
        for b in &self.blocks {
            kernels::layer_norm(&h, self.w(b.norm_w), self.w(b.norm_b), self.eps, &mut z);
            kernels::matvec(self.level, self.w(b.fc1_w), self.w(b.fc1_b), &z, &mut a);
            kernels::gelu(&mut a);
            kernels::matvec(self.level, self.w(b.fc2_w), self.w(b.fc2_b), &a, &mut c);
            for i in 0..hdim {
                h[i] += c[i];
            }
        }
        kernels::layer_norm(&h, self.w(self.out_norm_w), self.w(self.out_norm_b), self.eps, &mut z);
        self.heads(&z, x)
    }

    pub fn predict(&self, text: &str) -> Prediction {
        self.forward(&self.featurizer.transform(text))
    }

    /// Batched forward pass: identical arithmetic per text (same kernels, same order of
    /// accumulation), but the dense layers stream each weight row once per tile.
    pub fn predict_batch(&self, texts: &[&str]) -> Vec<Prediction> {
        const TILE: usize = 8;
        let mut out = Vec::with_capacity(texts.len());
        let hdim = self.hidden;
        let mut h = vec![0f32; TILE * hdim];
        let mut z = vec![0f32; TILE * hdim];
        let mut a = vec![0f32; TILE * hdim];
        let mut c = vec![0f32; TILE * hdim];
        for chunk in texts.chunks(TILE) {
            let n = chunk.len();
            let xs: Vec<Vec<(u32, f32)>> = chunk.iter().map(|t| self.featurizer.transform(t)).collect();
            let stem = self.w(self.stem_t);
            for (t, x) in xs.iter().enumerate() {
                let ht = &mut h[t * hdim..(t + 1) * hdim];
                ht.copy_from_slice(self.w(self.stem_b));
                for &(j, v) in x {
                    let j = j as usize;
                    kernels::axpy(self.level, ht, v, &stem[j * hdim..(j + 1) * hdim]);
                }
            }
            let (hs, zs, as_, cs) = (&mut h[..n * hdim], &mut z[..n * hdim], &mut a[..n * hdim], &mut c[..n * hdim]);
            for b in &self.blocks {
                for t in 0..n {
                    kernels::layer_norm(&hs[t * hdim..(t + 1) * hdim], self.w(b.norm_w), self.w(b.norm_b), self.eps, &mut zs[t * hdim..(t + 1) * hdim]);
                }
                kernels::matmat(self.level, self.w(b.fc1_w), self.w(b.fc1_b), zs, hdim, as_, hdim);
                kernels::gelu(as_);
                kernels::matmat(self.level, self.w(b.fc2_w), self.w(b.fc2_b), as_, hdim, cs, hdim);
                for i in 0..n * hdim {
                    hs[i] += cs[i];
                }
            }
            for (t, x) in xs.iter().enumerate() {
                let zt = &mut zs[t * hdim..(t + 1) * hdim];
                kernels::layer_norm(&hs[t * hdim..(t + 1) * hdim], self.w(self.out_norm_w), self.w(self.out_norm_b), self.eps, zt);
                out.push(self.heads(zt, x));
            }
        }
        out
    }

    /// Output heads + wide path + temperature softmax for one text.
    fn heads(&self, z: &[f32], x: &[(u32, f32)]) -> Prediction {
        let mut wide = vec![0f32; self.wide_cols];
        let wt = self.w(self.wide_t);
        for &(j, v) in x {
            let j = j as usize;
            for k in 0..self.wide_cols {
                wide[k] += v * wt[j * self.wide_cols + k];
            }
        }
        let mut probs = Vec::with_capacity(self.tasks.len());
        for t in &self.tasks {
            let k = t.labels.len();
            let mut logits = vec![0f32; k];
            kernels::matvec(self.level, self.w(t.head_w), self.w(t.head_b), z, &mut logits);
            let mut m = f32::NEG_INFINITY;
            for i in 0..k {
                logits[i] = (logits[i] + wide[t.wide_col + i]) / t.temperature;
                m = m.max(logits[i]);
            }
            let mut sum = 0f64;
            for l in &mut logits {
                *l = (*l - m).exp();
                sum += *l as f64;
            }
            probs.push(logits.iter().map(|&l| (l as f64 / sum) as f32).collect());
        }
        Prediction { probs }
    }
}
