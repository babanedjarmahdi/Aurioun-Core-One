//! BERT encoder (post-LayerNorm), mean pooling, optional linear intent head.
//!
//! Model files (written by training/export_text_encoder.py):
//!   model.json   architecture, tokenizer (pieces, scores, special ids, charsmap), intent
//!                labels, tensor table
//!   weights.bin  little-endian f32 tensors, then the int8 word table (one f32 scale per row)

use crate::charsmap::{base64_decode, Charsmap};
use crate::tokenizer::Tokenizer;
use aurioun_kernels::{self as k, Level};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

type T = (usize, usize); // (start, len) into the weight buffer

struct Layer {
    q: (T, T),
    k: (T, T),
    v: (T, T),
    o: (T, T),
    ln1: (T, T),
    fi: (T, T),
    fo: (T, T),
    ln2: (T, T),
}

pub struct IntentHead {
    pub labels: Vec<String>,
    w: T,
    b: T,
    temperature: f32,
}

#[derive(Debug, Clone)]
pub struct IntentPrediction {
    pub label: String,
    pub confidence: f32,
    pub ranked: Vec<(String, f32)>,
}

/// The attention output buffer, shared with the pool's threads; each writes only the
/// columns of the heads it handles.
struct CtxPtr(*mut f32);
// SAFETY: see the attention section of `embed_raw`: disjoint writes, joined before reuse.
unsafe impl Send for CtxPtr {}
unsafe impl Sync for CtxPtr {}

pub struct Encoder {
    pub tokenizer: Tokenizer,
    pub model_version: String,
    pub hidden: usize,
    pub max_tokens: usize,
    pub level: Level,
    pub intents: Option<IntentHead>,
    /// Worker threads that split each matrix product by output rows (results are identical
    /// to one thread). `None` or a 1-thread pool runs everything on the calling thread.
    pub pool: Option<k::pool::Pool>,
    weights: Vec<f32>,
    weights_i8: Vec<i8>,
    word_scale: T,
    heads: usize,
    inter: usize,
    eps: f32,
    word: T,
    pos: T,
    typ: T,
    ln: (T, T),
    layers: Vec<Layer>,
}

impl Encoder {
    pub fn load(dir: &Path) -> Result<Encoder, String> {
        let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("model.json")).map_err(|e| format!("model.json: {e}"))?)
            .map_err(|e| format!("model.json: {e}"))?;
        if meta["format"] != "aurioun-text-encoder/1" {
            return Err("unsupported model format".into());
        }
        // weights.bin = [all f32 tensors][all int8 tensors]; offsets are relative to each region.
        let wm = &meta["weights"];
        if wm["dtype"] != "mixed-le" {
            return Err("weights must be mixed-le (f32 region + int8 region)".into());
        }
        let nbytes = wm["bytes"].as_u64().ok_or("weights.bytes")? as usize;
        let f32_bytes = wm["f32_bytes"].as_u64().ok_or("weights.f32_bytes")? as usize;
        let mut f = std::fs::File::open(dir.join(wm["file"].as_str().unwrap_or("weights.bin"))).map_err(|e| format!("weights: {e}"))?;
        let flen = f.metadata().map_err(|e| e.to_string())?.len() as usize;
        if flen != nbytes || f32_bytes % 4 != 0 || f32_bytes > nbytes {
            return Err(format!("weights.bin is {flen} bytes, model.json says {nbytes} (f32 region {f32_bytes})"));
        }
        let mut weights = vec![0f32; f32_bytes / 4];
        let mut weights_i8 = vec![0i8; nbytes - f32_bytes];
        {
            // SAFETY: f32 and i8 have no invalid bit patterns; each view covers exactly its vector.
            let bytes = unsafe { std::slice::from_raw_parts_mut(weights.as_mut_ptr() as *mut u8, f32_bytes) };
            f.read_exact(bytes).map_err(|e| format!("weights: {e}"))?;
            let bytes = unsafe { std::slice::from_raw_parts_mut(weights_i8.as_mut_ptr() as *mut u8, weights_i8.len()) };
            f.read_exact(bytes).map_err(|e| format!("weights: {e}"))?;
        }
        let mut table: HashMap<String, (usize, Vec<usize>, bool)> = HashMap::new();
        for t in wm["tensors"].as_array().ok_or("tensor table")? {
            let shape: Vec<usize> = t["shape"].as_array().ok_or("shape")?.iter().filter_map(|d| d.as_u64().map(|d| d as usize)).collect();
            let is_i8 = t["dtype"] == "i8";
            let off = t["offset"].as_u64().ok_or("offset")? as usize;
            table.insert(t["name"].as_str().ok_or("name")?.to_string(), (if is_i8 { off } else { off / 4 }, shape, is_i8));
        }
        let get_i8 = |name: &str, want: &[usize]| -> Result<T, String> {
            let (start, shape, is_i8) = table.get(name).ok_or_else(|| format!("tensor {name} missing"))?;
            let len: usize = shape.iter().product();
            if !is_i8 || shape.as_slice() != want || start + len > weights_i8.len() {
                return Err(format!("tensor {name}: bad int8 tensor {shape:?}, expected {want:?}"));
            }
            Ok((*start, len))
        };
        let get = |name: &str, want: &[usize]| -> Result<T, String> {
            let (start, shape, is_i8) = table.get(name).ok_or_else(|| format!("tensor {name} missing"))?;
            if *is_i8 {
                return Err(format!("tensor {name} is int8, expected f32"));
            }
            if shape.as_slice() != want {
                return Err(format!("tensor {name}: shape {shape:?}, expected {want:?}"));
            }
            let len: usize = shape.iter().product();
            if start + len > weights.len() {
                return Err(format!("tensor {name} runs past the end of weights.bin"));
            }
            Ok((*start, len))
        };
        let a = &meta["architecture"];
        let num = |k: &str| a[k].as_u64().map(|v| v as usize).ok_or(format!("architecture.{k}"));
        let (hidden, n_layers, heads, inter, max_pos) = (num("hidden")?, num("layers")?, num("heads")?, num("intermediate")?, num("max_positions")?);
        let max_tokens = num("max_tokens")?.min(max_pos);
        let eps = a["eps"].as_f64().unwrap_or(1e-12) as f32;
        if hidden % heads != 0 {
            return Err("hidden must be divisible by heads".into());
        }

        let tk = &meta["tokenizer"];
        let pieces: Vec<String> = tk["pieces"].as_array().ok_or("pieces")?.iter().map(|p| p.as_str().unwrap_or("").to_string()).collect();
        let scores: Vec<f32> = tk["scores"].as_array().ok_or("scores")?.iter().map(|s| s.as_f64().unwrap_or(0.0) as f32).collect();
        if pieces.len() != scores.len() {
            return Err("pieces / scores length mismatch".into());
        }
        let id = |k: &str| tk[k].as_u64().map(|v| v as u32).ok_or(format!("tokenizer.{k}"));
        let charsmap = Charsmap::from_blob(&base64_decode(tk["charsmap"].as_str().ok_or("charsmap")?)?)?;
        let vocab = pieces.len();
        let tokenizer = Tokenizer::new(pieces, scores, id("unk_id")?, id("bos_id")?, id("eos_id")?, id("pad_id")?, tk["unk_score"].as_f64().unwrap_or(-20.0) as f32, charsmap);

        let pair = |p: &str, n: usize| -> Result<(T, T), String> { Ok((get(&format!("{p}.w"), &[n])?, get(&format!("{p}.b"), &[n])?)) };
        let lin = |p: &str, out: usize, inp: usize| -> Result<(T, T), String> { Ok((get(&format!("{p}.w"), &[out, inp])?, get(&format!("{p}.b"), &[out])?)) };
        let mut layers = Vec::new();
        for i in 0..n_layers {
            let p = |s: &str| format!("layer.{i}.{s}");
            layers.push(Layer {
                q: lin(&p("q"), hidden, hidden)?,
                k: lin(&p("k"), hidden, hidden)?,
                v: lin(&p("v"), hidden, hidden)?,
                o: lin(&p("o"), hidden, hidden)?,
                ln1: pair(&p("ln1"), hidden)?,
                fi: lin(&p("ffn_in"), inter, hidden)?,
                fo: lin(&p("ffn_out"), hidden, inter)?,
                ln2: pair(&p("ln2"), hidden)?,
            });
        }
        let intents = match meta.get("intents") {
            Some(iv) if iv.is_object() => {
                let labels: Vec<String> = iv["labels"].as_array().ok_or("intents.labels")?.iter().map(|l| l.as_str().unwrap_or("").to_string()).collect();
                let n = labels.len();
                Some(IntentHead { w: get("intent.w", &[n, hidden])?, b: get("intent.b", &[n])?, temperature: iv["temperature"].as_f64().unwrap_or(1.0) as f32, labels })
            }
            _ => None,
        };
        Ok(Encoder {
            word: get_i8("emb.word.q", &[vocab, hidden])?,
            word_scale: get("emb.word.scale", &[vocab])?,
            pos: get("emb.pos", &[max_pos, hidden])?,
            typ: get("emb.type0", &[hidden])?,
            ln: pair("emb.ln", hidden)?,
            tokenizer,
            model_version: meta["model_version"].as_str().unwrap_or("unknown").to_string(),
            hidden,
            max_tokens,
            level: Level::detect(),
            pool: Some(k::pool::Pool::new(k::pool::Pool::default_threads())),
            intents,
            weights,
            weights_i8,
            heads,
            inter,
            eps,
            layers,
        })
    }

    fn w(&self, t: T) -> &[f32] {
        &self.weights[t.0..t.0 + t.1]
    }

    /// Mean-pooled sentence embedding (not normalised), exactly as sentence-transformers.
    pub fn embed_raw(&self, text: &str) -> Vec<f32> {
        let ids = self.tokenizer.encode(text, self.max_tokens);
        let (n, h) = (ids.len(), self.hidden);
        let (pos, typ, scales) = (self.w(self.pos), self.w(self.typ), self.w(self.word_scale));
        let word = &self.weights_i8[self.word.0..self.word.0 + self.word.1];
        let mut x = vec![0f32; n * h];
        let mut tmp = vec![0f32; n * h];
        for (t, &id) in ids.iter().enumerate() {
            let id = id as usize;
            let (wr, pr, sc) = (&word[id * h..(id + 1) * h], &pos[t * h..(t + 1) * h], scales[id]);
            for i in 0..h {
                tmp[t * h + i] = wr[i] as f32 * sc + pr[i] + typ[i];
            }
            k::layer_norm(&tmp[t * h..(t + 1) * h], self.w(self.ln.0), self.w(self.ln.1), self.eps, &mut x[t * h..(t + 1) * h]);
        }
        let (mut q, mut kk, mut v, mut ctx) = (vec![0f32; n * h], vec![0f32; n * h], vec![0f32; n * h], vec![0f32; n * h]);
        let mut ffn = vec![0f32; n * self.inter];
        let d = h / self.heads;
        let scale = 1.0 / (d as f32).sqrt();
        for l in &self.layers {
            k::matmat_par(self.pool.as_ref(), self.level, self.w(l.q.0), self.w(l.q.1), &x, h, &mut q, h);
            k::matmat_par(self.pool.as_ref(), self.level, self.w(l.k.0), self.w(l.k.1), &x, h, &mut kk, h);
            k::matmat_par(self.pool.as_ref(), self.level, self.w(l.v.0), self.w(l.v.1), &x, h, &mut v, h);
            // Self-attention, heads split across the pool's threads. Each head reads q, k, v
            // and writes only its own columns of ctx, so the result does not depend on the
            // number of threads.
            let out = CtxPtr(ctx.as_mut_ptr());
            let (q, kk, v, level, heads) = (&q, &kk, &v, self.level, self.heads);
            let head = |hd: usize| {
                let out = &out;
                let mut scores = vec![0f32; n];
                {
                    let o = hd * d;
                    for i in 0..n {
                        let qi = &q[i * h + o..i * h + o + d];
                        let mut m = f32::NEG_INFINITY;
                        for j in 0..n {
                            let s = k::dot(level, qi, &kk[j * h + o..j * h + o + d]) * scale;
                            scores[j] = s;
                            m = m.max(s);
                        }
                        let mut sum = 0f32;
                        for s in scores.iter_mut().take(n) {
                            *s = (*s - m).exp();
                            sum += *s;
                        }
                        // SAFETY: columns o..o+d of row i belong to head hd only, and each head
                        // is handled by exactly one part; ctx outlives the parallel section.
                        let row = unsafe { std::slice::from_raw_parts_mut(out.0.add(i * h + o), d) };
                        row.fill(0.0);
                        for j in 0..n {
                            k::axpy(level, row, scores[j] / sum, &v[j * h + o..j * h + o + d]);
                        }
                    }
                }
            };
            match self.pool.as_ref().filter(|p| p.threads() > 1 && n >= 8) {
                Some(p) => p.run(heads, &head),
                None => (0..heads).for_each(head),
            }
            k::matmat_par(self.pool.as_ref(), self.level, self.w(l.o.0), self.w(l.o.1), &ctx, h, &mut tmp, h);
            for i in 0..n * h {
                tmp[i] += x[i];
            }
            for t in 0..n {
                k::layer_norm(&tmp[t * h..(t + 1) * h], self.w(l.ln1.0), self.w(l.ln1.1), self.eps, &mut x[t * h..(t + 1) * h]);
            }
            k::matmat_par(self.pool.as_ref(), self.level, self.w(l.fi.0), self.w(l.fi.1), &x, h, &mut ffn, self.inter);
            k::gelu(&mut ffn);
            k::matmat_par(self.pool.as_ref(), self.level, self.w(l.fo.0), self.w(l.fo.1), &ffn, self.inter, &mut tmp, h);
            for i in 0..n * h {
                tmp[i] += x[i];
            }
            for t in 0..n {
                k::layer_norm(&tmp[t * h..(t + 1) * h], self.w(l.ln2.0), self.w(l.ln2.1), self.eps, &mut x[t * h..(t + 1) * h]);
            }
        }
        let mut pooled = vec![0f32; h];
        for t in 0..n {
            for i in 0..h {
                pooled[i] += x[t * h + i];
            }
        }
        for p in &mut pooled {
            *p /= n as f32;
        }
        pooled
    }

    /// L2-normalised embedding (cosine similarity = dot product).
    pub fn embed(&self, text: &str) -> Vec<f32> {
        let mut e = self.embed_raw(text);
        let norm = e.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
        for v in &mut e {
            *v /= norm;
        }
        e
    }

    pub fn intent_from_embedding(&self, e: &[f32]) -> Option<IntentPrediction> {
        let head = self.intents.as_ref()?;
        let n = head.labels.len();
        let mut logits = vec![0f32; n];
        k::matvec(self.level, self.w(head.w), self.w(head.b), e, &mut logits);
        let m = logits.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let mut probs: Vec<f32> = logits.iter().map(|l| ((l - m) / head.temperature).exp()).collect();
        let s: f32 = probs.iter().sum();
        for p in &mut probs {
            *p /= s;
        }
        let mut ranked: Vec<(String, f32)> = head.labels.iter().cloned().zip(probs).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        Some(IntentPrediction { label: ranked[0].0.clone(), confidence: ranked[0].1, ranked })
    }
}
