//! Reimplementation of the training-time features (terraflow_mlm.features):
//!
//! - `normalize`  = `normalize_text` (Python `str` semantics)
//! - char block   = `TfidfVectorizer(analyzer="char_wb", ngram_range=(2,5), sublinear_tf=True)`
//! - word block   = `TfidfVectorizer(analyzer="word", token_pattern=r"(?u)\b[^\W\d_]\w*\b", ngram_range=(1,2), sublinear_tf=True)`
//! - lexical block = binary regex indicators, weight 1.0
//!
//! Each TF-IDF block: raw counts of in-vocabulary terms, tf -> 1 + ln(tf), times idf,
//! L2-normalised. Output is sparse (index, value) sorted by index.

use regex::Regex;
use std::collections::HashMap;

/// Python `str.isspace()`: Unicode White_Space plus the ASCII separators 0x1C-0x1F.
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `normalize_text` from training: digits, tatweel, diacritics, letter folding, lower, ws.
pub fn normalize(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    for c in text.chars() {
        let c = match c {
            '٠'..='٩' => char::from_u32('0' as u32 + (c as u32 - '٠' as u32)).unwrap(),
            '۰'..='۹' => char::from_u32('0' as u32 + (c as u32 - '۰' as u32)).unwrap(),
            '\u{0640}' => continue,
            '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' => continue,
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ى' | 'ئ' => 'ي',
            'ة' => 'ه',
            'ؤ' => 'و',
            c => c,
        };
        s.extend(c.to_lowercase());
    }
    // re.sub(r"\s+", " ", t).strip()
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for c in s.chars() {
        if py_space(c) {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
        }
    }
    out
}

/// sklearn `_char_wb_ngrams` on already-normalised text.
pub fn char_wb_ngrams(text: &str, min_n: usize, max_n: usize, mut emit: impl FnMut(&str)) {
    let mut buf = String::new();
    for word in text.split(py_space).filter(|w| !w.is_empty()) {
        let mut padded: Vec<char> = Vec::with_capacity(word.len() + 2);
        padded.push(' ');
        padded.extend(word.chars());
        padded.push(' ');
        let w_len = padded.len();
        for n in min_n..=max_n {
            let mut offset = 0;
            let take = |off: usize, buf: &mut String| {
                buf.clear();
                buf.extend(padded[off..(off + n).min(w_len)].iter());
            };
            take(offset, &mut buf);
            emit(&buf);
            while offset + n < w_len {
                offset += 1;
                take(offset, &mut buf);
                emit(&buf);
            }
            if offset == 0 {
                break; // sklearn: a short word (w_len <= n) is counted once
            }
        }
    }
}

pub struct Tokenizer {
    run: Regex,
    decimal_digit: Regex,
}

impl Tokenizer {
    pub fn new() -> Tokenizer {
        Tokenizer {
            // Python's \w on str = alphanumeric (L, N) or underscore.
            run: Regex::new(r"[\p{L}\p{N}_]+").unwrap(),
            decimal_digit: Regex::new(r"^\p{Nd}").unwrap(),
        }
    }

    /// `(?u)\b[^\W\d_]\w*\b`: maximal word runs whose first character is not a decimal
    /// digit or underscore (a match can only begin where the previous char is not \w).
    pub fn tokens<'a>(&self, text: &'a str) -> Vec<&'a str> {
        self.run
            .find_iter(text)
            .map(|m| m.as_str())
            .filter(|t| !t.starts_with('_') && !self.decimal_digit.is_match(t))
            .collect()
    }
}

impl Default for Tokenizer {
    fn default() -> Self {
        Tokenizer::new()
    }
}

/// One TF-IDF block with a fixed vocabulary.
pub struct TfidfBlock {
    pub vocab: HashMap<String, u32>,
    pub idf: Vec<f32>,
    pub offset: u32,
}

impl TfidfBlock {
    /// Counts -> sublinear tf -> idf -> L2, appended to `out` with the block offset.
    pub fn finish(&self, counts: &HashMap<u32, u32>, out: &mut Vec<(u32, f32)>) {
        let mut items: Vec<(u32, f64)> = counts
            .iter()
            .map(|(&i, &c)| (i, (1.0 + (c as f64).ln()) * self.idf[i as usize] as f64))
            .collect();
        let norm = items.iter().map(|(_, v)| v * v).sum::<f64>().sqrt();
        if norm > 0.0 {
            for it in &mut items {
                it.1 /= norm;
            }
        }
        items.sort_unstable_by_key(|it| it.0);
        out.extend(items.into_iter().map(|(i, v)| (i + self.offset, v as f32)));
    }
}

pub struct Featurizer {
    pub char_block: TfidfBlock,
    pub word_block: TfidfBlock,
    pub char_range: (usize, usize),
    pub word_range: (usize, usize),
    pub lexical: Vec<Regex>,
    pub lexical_offset: u32,
    pub dim: usize,
    tokenizer: Tokenizer,
}

impl Featurizer {
    pub fn new(
        char_block: TfidfBlock,
        word_block: TfidfBlock,
        char_range: (usize, usize),
        word_range: (usize, usize),
        lexical: Vec<Regex>,
        dim: usize,
    ) -> Featurizer {
        let lexical_offset = (char_block.idf.len() + word_block.idf.len()) as u32;
        Featurizer { char_block, word_block, char_range, word_range, lexical, lexical_offset, dim, tokenizer: Tokenizer::new() }
    }

    /// Sparse feature vector for one raw text, sorted by index.
    pub fn transform(&self, raw: &str) -> Vec<(u32, f32)> {
        let text = normalize(raw);
        let mut out = Vec::with_capacity(256);

        let mut counts: HashMap<u32, u32> = HashMap::with_capacity(256);
        char_wb_ngrams(&text, self.char_range.0, self.char_range.1, |g| {
            if let Some(&i) = self.char_block.vocab.get(g) {
                *counts.entry(i).or_default() += 1;
            }
        });
        self.char_block.finish(&counts, &mut out);

        counts.clear();
        let toks = self.tokenizer.tokens(&text);
        let mut gram = String::new();
        for n in self.word_range.0.max(1)..=self.word_range.1 {
            for w in toks.windows(n) {
                gram.clear();
                for (k, t) in w.iter().enumerate() {
                    if k > 0 {
                        gram.push(' ');
                    }
                    gram.push_str(t);
                }
                if let Some(&i) = self.word_block.vocab.get(gram.as_str()) {
                    *counts.entry(i).or_default() += 1;
                }
            }
        }
        self.word_block.finish(&counts, &mut out);

        for (j, re) in self.lexical.iter().enumerate() {
            if re.is_match(&text) {
                out.push((self.lexical_offset + j as u32, 1.0));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_matches_python() {
        assert_eq!(normalize("أرضٌ  إلى  آخر"), "ارض الي اخر");
        assert_eq!(normalize("مســـاحة ١٢٣ م"), "مساحه 123 م");
        assert_eq!(normalize("  VILLA\tR+1 \n"), "villa r+1");
        assert_eq!(normalize("a\u{1c}b"), "a b");
        assert_eq!(normalize(""), "");
    }

    fn grams(t: &str) -> Vec<String> {
        let mut v = Vec::new();
        char_wb_ngrams(t, 2, 5, |g| v.push(g.to_string()));
        v
    }

    #[test]
    fn char_wb_matches_sklearn() {
        // sklearn: CountVectorizer(analyzer="char_wb", ngram_range=(2,5)).build_analyzer()("ab")
        //   -> [' a', 'ab', 'b ', ' ab', 'ab ', ' ab ']
        assert_eq!(grams("ab"), vec![" a", "ab", "b ", " ab", "ab ", " ab "]);
        // a one-letter word: padded length 3 -> 2-grams, then the whole " a " once
        assert_eq!(grams("a"), vec![" a", "a ", " a "]);
        assert!(grams("").is_empty());
    }

    #[test]
    fn tokenizer_matches_python_pattern() {
        let t = Tokenizer::new();
        assert_eq!(t.tokens("شقه f3 للكراء 80m2 _x a_b 3d"), vec!["شقه", "f3", "للكراء", "a_b"]);
        assert_eq!(t.tokens("r+1 villa"), vec!["r", "villa"]);
    }
}
