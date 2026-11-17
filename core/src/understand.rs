//! Understanding: turn free text into a structured request.
//!
//! This layer is deliberately deterministic and small. It recognises the Core's own
//! intents (calculate, remember, recall, list capabilities) in Arabic, French and English,
//! and otherwise matches the request against the routing vocabulary that each Expert
//! declares in its manifest. When nothing matches, the result is `Unknown` and the Core
//! abstains; it does not pretend to understand.

use crate::logic;
use crate::registry::Entry;
use crate::text;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub component: String,
    pub capability: String,
    pub hits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Calculate { expression: String },
    Remember { text: String },
    Recall { query: String },
    Capabilities,
    Delegate { routes: Vec<Route> },
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Understanding {
    pub text: String,
    pub normalized: String,
    pub language: &'static str,
    pub intent: Intent,
}

const CALC_PREFIXES: &[&str] = &["calculate", "compute", "what is", "how much is", "calcule", "calculer", "combien font", "combien fait", "احسب", "كم يساوي", "كم هو"];
const REMEMBER_PREFIXES: &[&str] = &["remember that", "remember", "note that", "note", "souviens-toi que", "retiens que", "retiens", "mémorise", "memorise", "تذكر ان", "تذكر", "احفظ", "سجل"];
const RECALL_PREFIXES: &[&str] = &[
    "what do you know about", "what do you remember about", "recall", "search memory for", "search memory",
    "que sais-tu sur", "que sais tu sur", "rappelle-moi", "rappelle moi", "ماذا تعرف عن", "ماذا تتذكر عن", "ابحث في الذاكره عن", "ابحث في الذاكره",
];
const CAPABILITY_PHRASES: &[&str] = &["help", "what can you do", "capabilities", "list capabilities", "aide", "que peux-tu faire", "que peux tu faire", "ماذا تستطيع", "مساعده", "ماذا يمكنك"];

/// Strip a leading phrase (normalised comparison) and return the rest of the original text.
fn strip_prefix<'a>(original: &'a str, normalized: &str, prefixes: &[&str]) -> Option<&'a str> {
    for p in prefixes {
        let np = text::normalize(p);
        if normalized == np || normalized.starts_with(&format!("{np} ")) || normalized.starts_with(&format!("{np}:")) {
            // Drop the same number of words from the original text.
            let n_words = np.split(' ').count();
            let mut rest = original.trim_start();
            for _ in 0..n_words {
                rest = rest.trim_start();
                rest = rest.find(char::is_whitespace).map_or("", |i| &rest[i..]);
            }
            let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == ',');
            return Some(rest);
        }
    }
    None
}

const QUOTES: &[char] = &['"', '\'', '`', '«', '»', '“', '”', '‘', '’'];

pub fn understand(text_: &str, entries: &[Entry]) -> Understanding {
    // Pasted or relayed requests often arrive wrapped in quotes ("...", «...»).
    let core = text_.trim().trim_matches(|c: char| QUOTES.contains(&c) || c.is_whitespace());
    let normalized = text::normalize(core);
    let language = text::detect_language(core);
    let intent = classify(core, &normalized, entries);
    Understanding { text: text_.to_string(), normalized, language, intent }
}

fn classify(original: &str, normalized: &str, entries: &[Entry]) -> Intent {
    if normalized.is_empty() {
        return Intent::Unknown;
    }
    if CAPABILITY_PHRASES.iter().any(|p| {
        let np = text::normalize(p);
        normalized == np || normalized.trim_end_matches(['?', '؟', '!', '.']) == np
    }) {
        return Intent::Capabilities;
    }
    if let Some(rest) = strip_prefix(original, normalized, REMEMBER_PREFIXES) {
        if !rest.trim().is_empty() {
            return Intent::Remember { text: rest.trim().to_string() };
        }
    }
    if let Some(rest) = strip_prefix(original, normalized, RECALL_PREFIXES) {
        let q = rest.trim().trim_end_matches(['?', '؟']).to_string();
        if !q.is_empty() {
            return Intent::Recall { query: q };
        }
    }
    let calc_prefix = strip_prefix(original, normalized, CALC_PREFIXES);
    let candidate = calc_prefix.unwrap_or(original);
    if let Some((expr, share)) = logic::find_expression(candidate) {
        // Only treat it as a calculation if the maths is the point of the request.
        if calc_prefix.is_some() || share >= 0.6 {
            return Intent::Calculate { expression: expr };
        }
    }
    let routes = route(normalized, entries);
    if routes.is_empty() {
        Intent::Unknown
    } else {
        Intent::Delegate { routes }
    }
}

/// Every usable capability whose manifest routing vocabulary matches the request.
pub fn route(normalized: &str, entries: &[Entry]) -> Vec<Route> {
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.usable()) {
        let Some(m) = &e.manifest else { continue };
        for c in &m.capabilities {
            let Some(r) = &c.routing else { continue };
            let hits: Vec<String> = r
                .keywords
                .iter()
                .filter(|k| text::contains_phrase(normalized, &text::normalize(k)))
                .cloned()
                .collect();
            if hits.len() >= r.min_hits {
                out.push(Route { component: e.id.clone(), capability: c.name.clone(), hits });
            }
        }
    }
    out
}

impl Understanding {
    pub fn to_json(&self) -> Value {
        let intent = match &self.intent {
            Intent::Calculate { expression } => json!({"type": "calculate", "expression": expression}),
            Intent::Remember { text } => json!({"type": "remember", "text": text}),
            Intent::Recall { query } => json!({"type": "recall", "query": query}),
            Intent::Capabilities => json!({"type": "capabilities"}),
            Intent::Delegate { routes } => json!({"type": "delegate", "routes": routes.iter().map(|r| json!({
                "component": r.component, "capability": r.capability, "matched": r.hits})).collect::<Vec<_>>()}),
            Intent::Unknown => json!({"type": "unknown"}),
        };
        json!({"language": self.language, "normalized": self.normalized, "intent": intent})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intent(t: &str) -> Intent {
        understand(t, &[]).intent
    }

    #[test]
    fn core_intents_in_three_languages() {
        assert_eq!(intent("calculate 2 + 2"), Intent::Calculate { expression: "2 + 2".into() });
        assert_eq!(intent("احسب ٣ × ٤"), Intent::Calculate { expression: "٣ × ٤".into() });
        assert_eq!(intent("(120 * 3) / 2"), Intent::Calculate { expression: "(120 * 3) / 2".into() });
        assert_eq!(intent("remember that the client prefers Oran"), Intent::Remember { text: "the client prefers Oran".into() });
        assert_eq!(intent("تذكر الزبون يريد فيلا"), Intent::Remember { text: "الزبون يريد فيلا".into() });
        assert_eq!(intent("what do you know about Oran?"), Intent::Recall { query: "Oran".into() });
        assert_eq!(intent("que sais-tu sur Ahmed"), Intent::Recall { query: "Ahmed".into() });
        assert_eq!(intent("help"), Intent::Capabilities);
        assert_eq!(intent("ماذا تستطيع؟"), Intent::Capabilities);
    }

    #[test]
    fn wrapping_quotes_are_ignored() {
        assert_eq!(intent("\"calculate (1250 * 3) / 4\""), Intent::Calculate { expression: "(1250 * 3) / 4".into() });
        assert_eq!(intent("« remember that Oran is sunny »"), Intent::Remember { text: "Oran is sunny".into() });
        assert_eq!(intent("'help'"), Intent::Capabilities);
    }

    #[test]
    fn listing_numbers_are_not_calculations() {
        assert_eq!(intent("فيلا R+1 للبيع 300م"), Intent::Unknown);
        assert_eq!(intent("ارض 10*24 للبيع في حي البدر"), Intent::Unknown);
    }

    #[test]
    fn unknown_without_matching_expert() {
        assert_eq!(intent("tell me a story about dragons"), Intent::Unknown);
        assert_eq!(intent(""), Intent::Unknown);
        assert_eq!(intent("remember"), Intent::Unknown);
    }
}
