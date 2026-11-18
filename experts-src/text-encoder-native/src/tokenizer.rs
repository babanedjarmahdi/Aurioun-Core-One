//! Unigram tokenizer (SentencePiece model, as exported by training/aurioun_encoder.py).

use crate::charsmap::Charsmap;
use std::collections::HashMap;

pub const SPACE: char = '\u{2581}';

pub struct Tokenizer {
    index: HashMap<String, u32>,
    pub pieces: Vec<String>,
    scores: Vec<f32>,
    max_len: usize,
    unk_score: f32,
    pub unk_id: u32,
    pub bos_id: u32,
    pub eos_id: u32,
    pub pad_id: u32,
    charsmap: Charsmap,
}

/// Python `str.isspace()` (Unicode White_Space plus ASCII separators 0x1C-0x1F).
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

impl Tokenizer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(pieces: Vec<String>, scores: Vec<f32>, unk_id: u32, bos_id: u32, eos_id: u32, pad_id: u32, unk_score: f32, charsmap: Charsmap) -> Tokenizer {
        let index = pieces.iter().enumerate().map(|(i, p)| (p.clone(), i as u32)).collect();
        let max_len = pieces.iter().map(|p| p.chars().count()).max().unwrap_or(1);
        Tokenizer { index, pieces, scores, max_len, unk_score, unk_id, bos_id, eos_id, pad_id, charsmap }
    }

    fn special(&self, id: u32) -> bool {
        id == self.bos_id || id == self.eos_id || id == self.pad_id || id == self.unk_id
    }

    fn encode_word(&self, w: &str, out: &mut Vec<u32>) {
        let bounds: Vec<usize> = w.char_indices().map(|(i, _)| i).chain(std::iter::once(w.len())).collect();
        let n = bounds.len() - 1;
        let mut best = vec![f64::NEG_INFINITY; n + 1];
        let mut back = vec![(0usize, u32::MAX); n + 1];
        best[0] = 0.0;
        for i in 0..n {
            if best[i] == f64::NEG_INFINITY {
                continue;
            }
            let mut hit_single = false;
            for j in (i + 1)..=(n.min(i + self.max_len)) {
                let Some(&pid) = self.index.get(&w[bounds[i]..bounds[j]]) else { continue };
                if self.special(pid) {
                    continue;
                }
                if j == i + 1 {
                    hit_single = true;
                }
                let s = best[i] + self.scores[pid as usize] as f64;
                if s > best[j] {
                    best[j] = s;
                    back[j] = (i, pid);
                }
            }
            if !hit_single {
                let s = best[i] + self.unk_score as f64;
                if s > best[i + 1] {
                    best[i + 1] = s;
                    back[i + 1] = (i, self.unk_id);
                }
            }
        }
        let mut ids = Vec::new();
        let mut j = n;
        while j > 0 {
            let (i, pid) = back[j];
            ids.push(pid);
            j = i;
        }
        ids.reverse();
        let start = out.len();
        for pid in ids {
            if pid == self.unk_id && out.len() > start && out.last() == Some(&self.unk_id) {
                continue; // fuse consecutive <unk> within a word, as the reference does
            }
            out.push(pid);
        }
    }

    /// `<s>` + pieces (truncated) + `</s>`.
    pub fn encode(&self, text: &str, max_tokens: usize) -> Vec<u32> {
        let norm = self.charsmap.normalize(text);
        let mut ids = vec![self.bos_id];
        let mut word = String::new();
        for w in norm.split(py_space).filter(|w| !w.is_empty()) {
            word.clear();
            word.push(SPACE);
            word.push_str(w);
            self.encode_word(&word, &mut ids);
            if ids.len() >= max_tokens - 1 {
                break;
            }
        }
        ids.truncate(max_tokens - 1);
        ids.push(self.eos_id);
        ids
    }
}
