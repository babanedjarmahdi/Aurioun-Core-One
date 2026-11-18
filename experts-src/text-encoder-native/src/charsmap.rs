//! SentencePiece "precompiled" normaliser: a darts-clone double-array trie mapping UTF-8
//! sequences to replacement strings (NFKC-style folding: full-width letters, Arabic
//! presentation forms, ligatures, control characters).

use std::collections::HashMap;
use std::sync::Mutex;

pub struct Charsmap {
    trie: Vec<u32>,
    normalized: Vec<u8>,
    cache: Mutex<HashMap<char, Option<String>>>,
}

fn offset(u: u32) -> usize {
    ((u >> 10) << ((u & (1 << 9)) >> 6)) as usize
}

impl Charsmap {
    pub fn from_blob(blob: &[u8]) -> Result<Charsmap, String> {
        if blob.len() < 4 {
            return Err("charsmap too short".into());
        }
        let trie_size = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
        if 4 + trie_size > blob.len() || trie_size % 4 != 0 {
            return Err("charsmap trie size out of range".into());
        }
        let trie = blob[4..4 + trie_size].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        Ok(Charsmap { trie, normalized: blob[4 + trie_size..].to_vec(), cache: Mutex::new(HashMap::new()) })
    }

    /// Value of the first (shortest) key that is a prefix of `key`.
    fn lookup(&self, key: &[u8]) -> Option<usize> {
        let a = &self.trie;
        let mut pos = 0usize;
        let mut unit = *a.first()?;
        pos ^= offset(unit);
        for &c in key {
            if c == 0 {
                break;
            }
            pos ^= c as usize;
            unit = *a.get(pos)?;
            if unit & ((1u32 << 31) | 0xFF) != c as u32 {
                return None;
            }
            pos ^= offset(unit);
            if (unit >> 8) & 1 == 1 {
                return Some((a.get(pos)? & ((1u32 << 31) - 1)) as usize);
            }
        }
        None
    }

    fn transform(&self, ch: char) -> Option<String> {
        if let Some(hit) = self.cache.lock().unwrap().get(&ch) {
            return hit.clone();
        }
        let mut buf = [0u8; 4];
        let out = self.lookup(ch.encode_utf8(&mut buf).as_bytes()).and_then(|i| {
            let end = self.normalized[i..].iter().position(|&b| b == 0).map(|p| i + p)?;
            String::from_utf8(self.normalized[i..end].to_vec()).ok()
        });
        self.cache.lock().unwrap().insert(ch, out.clone());
        out
    }

    /// Per-character normalisation (multi-character grapheme clusters are not merged first).
    pub fn normalize(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            match self.transform(ch) {
                Some(s) => out.push_str(&s),
                None => out.push(ch),
            }
        }
        out
    }
}

/// Minimal standard base64 decoder (no dependency).
pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut acc = 0u32;
        let mut n = 0;
        for &c in chunk {
            if c == b'=' {
                break;
            }
            acc = (acc << 6) | val(c).ok_or("invalid base64")?;
            n += 1;
        }
        match n {
            4 => out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]),
            3 => {
                acc <<= 6;
                out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8]);
            }
            2 => {
                acc <<= 12;
                out.push((acc >> 16) as u8);
            }
            0 => {}
            _ => return Err("truncated base64".into()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip_values() {
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert!(base64_decode("T$==").is_err());
    }
}
