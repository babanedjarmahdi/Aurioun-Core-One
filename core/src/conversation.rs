//! Conversation memory: the turns of a chat, kept on disk next to the other data.
//!
//! `/v1/ask` with a `conversation` id reads the last turns of that conversation before the
//! request is understood, hands them to the language model when the Core falls back to it,
//! and appends the new turn afterwards. Storage is one JSONL file per conversation under
//! `data/conversations/`, so a conversation survives restarts and can be listed or cleared
//! through the management API. Ids are restricted to letters, digits, `-` and `_`.

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Longest conversation id accepted from a caller.
pub const MAX_ID: usize = 64;
/// A stored turn is cut at this many characters: a 25 KB attachment must not fill the
/// context of every later message.
pub const MAX_TURN_CHARS: usize = 4_000;
/// How many turns are rewritten when a conversation file grows past `TRIM_AT`.
const KEEP_TURNS: usize = 200;
const TRIM_AT: usize = 400;
/// Distinguishes the temporary file of each concurrent trim rewrite.
static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One message of a conversation: who said it and what was said.
#[derive(Debug, Clone)]
pub struct Turn {
    pub at: u64,
    pub role: String,
    pub text: String,
}

impl Turn {
    pub fn json(&self) -> Value {
        json!({"at": self.at, "role": self.role, "text": self.text})
    }
}

/// `Some(id)` when `id` is usable as a conversation id; patterns are confined to one
/// file name (no separators, no dots, no `..`).
pub fn clean_id(id: &str) -> Option<String> {
    let id = id.trim();
    let ok = !id.is_empty() && id.len() <= MAX_ID && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    // `CON`, `NUL`, `COM1` … are devices on Windows even as `<dir>/CON.jsonl`, so an id that
    // is one would read or write the console instead of a file.
    if !ok || reserved_name(id) {
        return None;
    }
    Some(id.to_string())
}

/// True for the Win32 device names (the id is the file stem; no extension follows).
fn reserved_name(id: &str) -> bool {
    let stem = id.trim_end_matches([' ', '.']).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
}

/// Cut a turn to `MAX_TURN_CHARS` characters without splitting a character.
pub fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_TURN_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_TURN_CHARS).collect();
    out.push('…');
    out
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The conversation folder (`<data>/conversations`).
#[derive(Clone)]
pub struct Conversations {
    dir: PathBuf,
}

impl Conversations {
    pub fn new(data_dir: &Path) -> Self {
        Conversations { dir: data_dir.join("conversations") }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.jsonl"))
    }

    fn read(&self, id: &str) -> Vec<Turn> {
        let Some(id) = clean_id(id) else { return Vec::new() };
        let Ok(text) = std::fs::read_to_string(self.path(&id)) else { return Vec::new() };
        text.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|v| {
                Some(Turn {
                    at: v.get("at").and_then(Value::as_u64).unwrap_or(0),
                    role: v.get("role").and_then(Value::as_str).unwrap_or("user").to_string(),
                    text: v.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                })
            })
            .collect()
    }

    /// Append one turn. The file is rewritten to its last `KEEP_TURNS` turns once it grows
    /// past `TRIM_AT`, so a long conversation stays small.
    pub fn append(&self, id: &str, role: &str, text: &str) -> std::io::Result<Turn> {
        let Some(id) = clean_id(id) else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad conversation id"));
        };
        std::fs::create_dir_all(&self.dir)?;
        // Appending is a read-modify-write in the trim path and a two-part write otherwise, so
        // two threads on the same conversation could interleave or lose a turn. One lock for
        // all conversations: appends are short and this is a single-process store.
        static APPEND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = APPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let turn = Turn { at: now_ms(), role: role.to_string(), text: clip(text) };
        let path = self.path(&id);
        let keep = match std::fs::read_to_string(&path) {
            Ok(existing) if existing.lines().count() >= TRIM_AT => existing
                .lines()
                .rev()
                .take(KEEP_TURNS)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
            _ => String::new(),
        };
        if keep.is_empty() {
            // One buffered write: a turn is never split into two writes another thread can
            // land between.
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
            f.write_all(format!("{}\n", turn.json()).as_bytes())?;
            f.sync_data()?;
        } else {
            let tmp = path.with_extension(format!("jsonl.{}.tmp", NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::write(&tmp, format!("{keep}{}\n", turn.json()))?;
            std::fs::rename(&tmp, &path)?;
        }
        Ok(turn)
    }

    /// The last `max_turns` turns, dropping the oldest until they fit in `max_chars`.
    pub fn recent(&self, id: &str, max_turns: usize, max_chars: usize) -> Vec<Turn> {
        let mut turns = self.read(id);
        if turns.len() > max_turns {
            turns.drain(..turns.len() - max_turns);
        }
        while turns.iter().map(|t| t.text.chars().count()).sum::<usize>() > max_chars {
            turns.remove(0);
        }
        turns
    }

    /// Every turn of a conversation (bounded by the on-disk trim).
    pub fn get(&self, id: &str) -> Vec<Turn> {
        self.read(id)
    }

    /// Delete a conversation. Returns how many turns were removed.
    pub fn clear(&self, id: &str) -> std::io::Result<usize> {
        let Some(id) = clean_id(id) else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad conversation id"));
        };
        let n = self.read(&id).len();
        match std::fs::remove_file(self.path(&id)) {
            Ok(()) => Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// The conversations on disk, most recently updated first.
    pub fn list(&self) -> Vec<Value> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out: Vec<(u64, Value)> = Vec::new();
        for e in dir.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(clean_id) else { continue };
            let turns = self.read(&id);
            let updated = turns.last().map(|t| t.at).unwrap_or(0);
            out.push((updated, json!({"id": id, "turns": turns.len(), "updated_ms": updated})));
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out.into_iter().map(|(_, v)| v).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("aurioun-conv-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn ids_are_confined_to_one_file_name() {
        assert_eq!(clean_id("abc-123_x").as_deref(), Some("abc-123_x"));
        assert_eq!(clean_id("  chat1 ").as_deref(), Some("chat1"));
        for bad in ["", "..", "../x", "a/b", "a.b", "x y", "CON", "nul", "COM1", "lpt9", &"a".repeat(MAX_ID + 1)] {
            assert!(clean_id(bad).is_none(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn turns_round_trip_and_recent_honours_turn_and_char_limits() {
        let dir = temp_dir("recent");
        let c = Conversations::new(&dir);
        c.append("chat1", "user", "premier message").unwrap();
        c.append("chat1", "core", "première réponse").unwrap();
        c.append("chat1", "user", "deuxième message").unwrap();

        let all = c.get("chat1");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].role, "user");
        assert_eq!(all[2].text, "deuxième message");

        let two = c.recent("chat1", 2, 10_000);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].text, "première réponse");

        let tiny = c.recent("chat1", 10, 5);
        assert_eq!(tiny.len(), 0);
        assert!(c.recent("unknown", 5, 1000).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_turn_is_clipped_and_the_file_is_trimmed() {
        let dir = temp_dir("trim");
        let c = Conversations::new(&dir);
        let long = "x".repeat(MAX_TURN_CHARS + 500);
        let t = c.append("chat1", "user", &long).unwrap();
        assert_eq!(t.text.chars().count(), MAX_TURN_CHARS + 1);

        for i in 0..TRIM_AT + 20 {
            c.append("chat1", "user", &format!("m{i}")).unwrap();
        }
        let kept = c.get("chat1");
        // The file is rewritten to KEEP_TURNS once it reaches TRIM_AT and then grows again,
        // so it never holds more than TRIM_AT turns.
        assert!(kept.len() < TRIM_AT, "kept {}", kept.len());
        assert!(kept.len() >= KEEP_TURNS, "kept {}", kept.len());
        assert_eq!(kept.last().unwrap().text, format!("m{}", TRIM_AT + 19));

        let listed = c.list();
        assert_eq!(listed[0]["id"], "chat1");
        assert_eq!(c.clear("chat1").unwrap(), kept.len());
        assert!(c.get("chat1").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
