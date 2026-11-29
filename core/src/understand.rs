//! Understanding: turn free text into a structured request.
//!
//! This layer is deliberately deterministic and small. It recognises the Core's own
//! intents (calculate, remember, recall, list capabilities) in Arabic, French and English,
//! and otherwise matches the request against the routing vocabulary that each Expert
//! declares in its manifest. When nothing matches, the result is `Unknown` and the Core
//! abstains; it does not pretend to understand.
//!
//! When the exact rules do not decide (keyword routing or nothing), the engine may ask a
//! `text.intent` Expert (the multilingual sentence encoder) and call `apply_model`. The
//! model only overrides when it is confident; `source` records which layer decided
//! (`rules`, `model`, `keywords`, `none`).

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
    /// An Expert that takes the whole request (manifest routing `exclusive`), chosen by a
    /// pattern or an intent-model label; its output is the answer.
    Handoff { route: Route },
    Greeting,
    /// A task for the language model ("صنف…", "summarize…", "translate…", "rédige…").
    Instruct,
    Unknown,
}

/// Core-owned intents that are statements; domain statement intents come from manifests (`statement_only: true`).
const STATEMENT_ONLY: &[&str] = &["memory.remember"];

fn is_statement_only(label: &str, entries: &[Entry]) -> bool {
    STATEMENT_ONLY.contains(&label)
        || entries.iter().filter(|e| e.usable()).filter_map(|e| e.manifest.as_ref()).flat_map(|m| &m.capabilities).any(|c| {
            c.routing.as_ref().is_some_and(|r| r.statement_only && r.intents.iter().any(|i| i == label))
        })
}
/// The model's answer is used only at or above this probability.
pub const MODEL_MIN_CONFIDENCE: f64 = 0.5;
/// A confident "out of scope" overrides a keyword match only at or above this.
const MODEL_VETO_CONFIDENCE: f64 = 0.8;
/// At or above this, the model's decision that a non-question is one of its statements (a
/// listing, a note to save) is not overridden by routing by meaning.
const MODEL_KEEP_STATEMENT: f64 = 0.9;

#[derive(Debug, Clone)]
pub struct Understanding {
    pub text: String,
    pub normalized: String,
    pub language: &'static str,
    pub intent: Intent,
    /// Which layer decided: "rules", "model", "keywords" or "none".
    pub source: &'static str,
    /// The `text.intent` prediction, when the model was consulted.
    pub model: Option<Value>,
    /// The closest capabilities by meaning (routing examples), when scored.
    pub meaning: Option<Value>,
    /// The decision before routing by meaning (intent, source): used when every capability
    /// reached by meaning declines the request.
    pub before_meaning: Option<(Intent, &'static str)>,
}

const CALC_PREFIXES: &[&str] = &[
    "calculate", "compute", "what is", "how much is", "calcule", "calculer", "combien font", "combien fait",
    "احسب لي", "احسب", "كم يساوي", "كم هو", "شحال يجي", "شحال يساوي", "شحال",
];
const REMEMBER_PREFIXES: &[&str] = &["remember that", "remember", "note that", "note", "souviens-toi que", "retiens que", "retiens", "mémorise", "memorise", "تذكر ان", "تذكر", "احفظ", "سجل"];
const RECALL_PREFIXES: &[&str] = &[
    "what do you know about", "what do you remember about", "recall", "search memory for", "search memory",
    "que sais-tu sur", "que sais tu sur", "rappelle-moi", "rappelle moi", "ماذا تعرف عن", "ماذا تتذكر عن", "ابحث في الذاكره عن", "ابحث في الذاكره",
    "ذكرني بالملاحظات على", "ذكرني بملاحظات", "ذكرني ب", "ذكرني", "واش سجلنا على", "شنو سجلنا على",
];
/// A request starting with one of these general instruction verbs routes to the language
/// model fallback when installed; domain-specific verbs belong in Expert manifests.
const INSTRUCT_PREFIXES: &[&str] = &[
    "قم", "صنف", "رتب", "لخص", "ترجم", "اكتب لي", "اكتب", "اشرح لي", "اشرح", "استخرج", "اعد صياغه", "حرر", "انشئ", "اقترح", "قارن",
    "classify", "sort", "summarize", "summarise", "translate", "write", "draft", "explain", "extract", "rephrase", "suggest", "compare",
    "classe", "trie", "résume", "resume", "traduis", "écris", "ecris", "rédige", "redige", "explique", "extrais", "reformule", "propose",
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

/// Pasted or relayed requests often arrive wrapped in quotes ("...", «...»).
pub fn strip_quotes(text_: &str) -> &str {
    text_.trim().trim_matches(|c: char| QUOTES.contains(&c) || c.is_whitespace())
}

pub fn understand(text_: &str, entries: &[Entry]) -> Understanding {
    understand_routed(text_, text_, entries)
}

/// `routing` decides an Expert that takes the request whole (manifest `exclusive` routing);
/// `text_` is the whole request, attachment included. The two differ when the web console
/// inlines an attached file: the file is answered over, but only what the user asked may
/// hand the request to an Expert that accepts nothing else.
pub fn understand_routed(text_: &str, routing: &str, entries: &[Entry]) -> Understanding {
    // What the user asked decides everything the Core understands (prefixes, keywords,
    // calculations, language). The full text is kept only for the answer and the fallback.
    // Before this, a CSV's "فيلا / أرض" words chose the listing Experts for a request that
    // only said "put this file in Excel".
    let asked = strip_quotes(routing);
    let normalized = text::normalize(asked);
    let language = text::detect_language(asked);
    let intent = classify(asked, &normalized, &normalized, entries);
    let source = match intent {
        Intent::Delegate { .. } => "keywords",
        Intent::Unknown => "none",
        _ => "rules",
    };
    Understanding { text: text_.to_string(), normalized, language, intent, source, model: None, meaning: None, before_meaning: None }
}

impl Understanding {
    /// Route by meaning: when the request is closest to some capability's examples (see
    /// `router`), and the model did not settle it as one of the Core's own intents, it goes
    /// to that capability. This is how a newly installed Expert gets requests without any
    /// retraining.
    ///
    /// The model's own intents (calculate, remember, recall, help, greeting) are kept. Its
    /// other decisions are kept too, unless the closest capability is one routed by meaning
    /// only (it declares examples but no keywords): the intent model was trained before such
    /// capabilities existed and cannot know them, while their examples can.
    pub fn apply_semantic(&mut self, scored: &[(Route, f64)], entries: &[Entry]) {
        self.meaning = Some(json!(scored
            .iter()
            .take(3)
            .map(|(r, s)| json!({"component": r.component, "capability": r.capability, "score": (s * 1e4).round() / 1e4}))
            .collect::<Vec<_>>()));
        let routes = crate::router::select(scored);
        if routes.is_empty() {
            return;
        }
        let meaning_only = |r: &Route| {
            entries.iter().filter(|e| e.id == r.component).filter_map(|e| e.manifest.as_ref()).flat_map(|m| &m.capabilities).any(|c| {
                c.name == r.capability && c.routing.as_ref().is_some_and(|rt| rt.keywords.is_empty())
            })
        };
        // What keywords decided, or nobody understood, may be routed by meaning. What the
        // intent model decided (a listing, a property search, out of scope) is overridden only
        // by a capability the model cannot know: one declared by examples alone. Measured on
        // the intent test sets: without this, off-topic questions ("كم سعر الدولار في السوق
        // السوداء؟") reached the listing Experts by meaning.
        // A capability declared by examples alone (unit conversion, a tool) is asked for in
        // one sentence. When the model is sure that a record (three lines or more, or with a
        // phone number) is a statement it knows (a listing, a note to save), meaning does not
        // override it. Measured on RE-Gold (2026-11-24): real listings without routing
        // keywords ("طالب 24000 للمترا / عقد بوتكي") went to units.convert at 0.62–0.71 while
        // the model said listing at 0.91–1.0; one-line conversions ("8 كيلومتر كم متر") are
        // also called listings by the model, so they stay with routing by meaning.
        let sure_statement = self.source == "model"
            && !self.is_question()
            && self.is_record(entries)
            && self.model.as_ref().is_some_and(|m| {
                m["confidence"].as_f64().unwrap_or(0.0) >= MODEL_KEEP_STATEMENT && is_statement_only(m["intent"].as_str().unwrap_or(""), entries)
            });
        if sure_statement {
            return;
        }
        let overridable = match self.intent {
            Intent::Delegate { .. } | Intent::Unknown | Intent::Handoff { .. } if self.source == "model" => meaning_only(&routes[0]),
            Intent::Delegate { .. } | Intent::Unknown => true,
            // A general instruction ("قم …", "extract …") is the language model's job
            // unless an Expert declares exactly this request by examples alone: the prefix
            // rule cannot know capabilities installed after it, the encoder can.
            Intent::Instruct => meaning_only(&routes[0]),
            _ => false,
        };
        if !overridable {
            return;
        }
        self.before_meaning = Some((self.intent.clone(), self.source));
        self.intent = Intent::Delegate { routes };
        self.source = "meaning";
    }

    /// A record rather than a sentence: three non-empty lines or more, or a text matching
    /// an installed Expert capability's `record_patterns`.
    pub fn is_record(&self, entries: &[Entry]) -> bool {
        self.text.lines().filter(|l| !l.trim().is_empty()).count() >= 3
            || entries
                .iter()
                .filter(|e| e.usable())
                .filter_map(|e| e.manifest.as_ref())
                .flat_map(|m| &m.capabilities)
                .filter_map(|c| c.routing.as_ref())
                .any(|r| r.record_patterns.iter().any(|p| pattern_matches(p, &self.text)))
    }

    /// Intent type as named in the JSON output ("calculate", "delegate", ...).
    pub fn kind(&self) -> &'static str {
        match self.intent {
            Intent::Calculate { .. } => "calculate",
            Intent::Remember { .. } => "remember",
            Intent::Recall { .. } => "recall",
            Intent::Capabilities => "capabilities",
            Intent::Delegate { .. } => "delegate",
            Intent::Handoff { .. } => "handoff",
            Intent::Greeting => "greeting",
            Intent::Instruct => "instruct",
            Intent::Unknown => "unknown",
        }
    }

    /// The exact rules decided nothing definite, so a learned model may help.
    pub fn needs_model(&self, entries: &[Entry]) -> bool {
        !self.normalized.is_empty() && matches!(self.intent, Intent::Delegate { .. } | Intent::Unknown) && !self.is_confident_statement(entries)
    }

    /// A keyword-routed statement with strong evidence: at least 3 distinct routing
    /// keywords, or a quantity using units declared by a matched Expert manifest.
    pub fn is_confident_statement(&self, entries: &[Entry]) -> bool {
        let Intent::Delegate { routes } = &self.intent else { return false };
        if self.is_question() {
            return false;
        }
        let mut hits: Vec<&str> = routes.iter().flat_map(|r| r.hits.iter().map(String::as_str)).collect();
        hits.sort_unstable();
        hits.dedup();
        hits.len() >= 3 || has_quantity_for(&self.normalized, routes, entries)
    }

    #[inline]
    pub fn is_clear_statement(&self, entries: &[Entry]) -> bool {
        self.is_confident_statement(entries)
    }

    /// Refine the understanding with a `text.intent` prediction.
    pub fn apply_model(&mut self, label: &str, confidence: f64, entries: &[Entry]) {
        self.apply_ranked(&[(label.to_string(), confidence)], entries);
    }

    /// True when the request is phrased as a question (ends with ? or ؟).
    pub fn is_question(&self) -> bool {
        strip_quotes(&self.text).trim_end_matches(['.', ' ', '!']).ends_with(['?', '؟'])
    }

    /// Refine with the model's ranked intents (best first). Statement-only intents
    /// (`memory.remember` or manifest `statement_only: true`) are set aside for questions,
    /// with probability renormalised over remaining candidates.
    pub fn apply_ranked(&mut self, ranked: &[(String, f64)], entries: &[Entry]) {
        let Some((top, top_p)) = ranked.first() else { return };
        let question = self.is_question();
        let excluded: f64 = if question { ranked.iter().filter(|(l, _)| is_statement_only(l, entries)).map(|(_, p)| p).sum() } else { 0.0 };
        let pick = ranked.iter().find(|(l, _)| !(question && is_statement_only(l, entries)));
        let (label, confidence) = match pick {
            Some((l, p)) => (l.as_str(), p / (1.0 - excluded).max(1e-9)),
            None => {
                self.model = Some(json!({"intent": top, "confidence": top_p, "set_aside_for_question": true}));
                return;
            }
        };
        self.model = Some(if label == top.as_str() {
            json!({"intent": label, "confidence": confidence})
        } else {
            json!({"intent": label, "confidence": (confidence * 1e4).round() / 1e4, "model_top": top, "model_top_confidence": top_p,
                   "note": "a question cannot match a statement-only intent"})
        });
        if confidence < MODEL_MIN_CONFIDENCE {
            return; // not sure: keep whatever the keywords said
        }
        let core = strip_quotes(&self.text).to_string();
        let new = match label {
            "greeting" => Some(Intent::Greeting),
            "help" => Some(Intent::Capabilities),
            "memory.remember" => Some(Intent::Remember { text: core }),
            "memory.recall" => Some(Intent::Recall { query: core.trim_end_matches(['?', '؟']).trim_end().to_string() }),
            "calculate" => logic::find_expression(&core).map(|(expression, _)| Intent::Calculate { expression }),
            "out_of_scope" if matches!(self.intent, Intent::Handoff { .. }) => None,
            "out_of_scope" if !matches!(self.intent, Intent::Delegate { .. }) || confidence >= MODEL_VETO_CONFIDENCE => Some(Intent::Unknown),
            "out_of_scope" => None,
            // Any domain label is resolved strictly via Expert manifests (`routing.intents`):
            label => intent_route(label, entries),
        };
        if let Some(i) = new {
            self.intent = i;
            self.source = "model";
        }
    }
}

/// True if the (normalised) text has a number directly followed by a unit that one of the
/// routed capabilities declares in its manifest (`quantity_units`, `quantity_prefixes`).
/// The Core holds no unit vocabulary of its own: a capability that declares none gives no
/// quantity evidence.
fn has_quantity_for(normalized: &str, routes: &[Route], entries: &[Entry]) -> bool {
    let mut units: Vec<&str> = Vec::new();
    let mut prefixes: Vec<&str> = Vec::new();
    for r in routes {
        let Some(m) = entries.iter().find(|e| e.id == r.component).and_then(|e| e.manifest.as_ref()) else { continue };
        for c in m.capabilities.iter().filter(|c| c.name == r.capability) {
            let Some(routing) = c.routing.as_ref() else { continue };
            units.extend(routing.quantity_units.iter().map(String::as_str));
            prefixes.extend(routing.quantity_prefixes.iter().map(String::as_str));
        }
    }
    if units.is_empty() && prefixes.is_empty() {
        return false;
    }
    has_quantity_with(normalized, &units, &prefixes)
}

/// True if the (normalised) text has a number directly followed by one of `units` or by a
/// word starting with one of `prefixes` (covering declared plurals/variants).
fn has_quantity_with(normalized: &str, units: &[&str], prefixes: &[&str]) -> bool {
    let chars: Vec<char> = normalized.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() || (i > 0 && chars[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        if j + 1 < chars.len() && matches!(chars[j], '.' | ',') && chars[j + 1].is_ascii_digit() {
            j += 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
        }
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        let word: String = chars[j..].iter().take_while(|c| c.is_alphanumeric()).collect();
        if units.contains(&word.as_str()) || prefixes.iter().any(|p| word.starts_with(p)) {
            return true;
        }
        i = j.max(i + 1);
    }
    false
}

/// Every usable capability that declares routing, matched or not (used when the model
/// recognises a listing that shares no keyword with any manifest).
pub fn all_routes(entries: &[Entry]) -> Vec<Route> {
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.usable()) {
        let Some(m) = &e.manifest else { continue };
        // only capabilities routable by keywords: one that declares examples only is reached
        // by meaning, never by this catch-all
        for c in m.capabilities.iter().filter(|c| c.routing.as_ref().is_some_and(|r| !r.keywords.is_empty())) {
            out.push(Route { component: e.id.clone(), capability: c.name.clone(), hits: vec![] });
        }
    }
    out
}

fn classify(original: &str, normalized: &str, routing_norm: &str, entries: &[Entry]) -> Intent {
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
    if let Some(route) = exclusive_route(routing_norm, entries) {
        return Intent::Handoff { route };
    }
    if strip_prefix(original, normalized, INSTRUCT_PREFIXES).is_some_and(|rest| !rest.trim().is_empty()) {
        return Intent::Instruct;
    }
    let routes = route(normalized, entries);
    if routes.is_empty() {
        Intent::Unknown
    } else {
        Intent::Delegate { routes }
    }
}

fn pattern_matches(pat: &str, normalized: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<regex::Regex>>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap();
    c.entry(pat.to_string()).or_insert_with(|| regex::Regex::new(pat).ok()).as_ref().is_some_and(|re| re.is_match(normalized))
}

/// The capability that takes this whole request: manifest routing `exclusive` with a
/// pattern that matches. Public so the engine can keep such requests in one piece.
pub fn exclusive_route(normalized: &str, entries: &[Entry]) -> Option<Route> {
    for e in entries.iter().filter(|e| e.usable()) {
        let Some(m) = &e.manifest else { continue };
        for c in &m.capabilities {
            let Some(r) = c.routing.as_ref().filter(|r| r.exclusive) else { continue };
            if let Some(p) = r.patterns.iter().find(|p| pattern_matches(p, normalized)) {
                return Some(Route { component: e.id.clone(), capability: c.name.clone(), hits: vec![format!("pattern {p}")] });
            }
        }
    }
    None
}

/// An intent-model label that a manifest claims (routing `intents`).
fn intent_route(label: &str, entries: &[Entry]) -> Option<Intent> {
    let mut routes = Vec::new();
    for e in entries.iter().filter(|e| e.usable()) {
        let Some(m) = &e.manifest else { continue };
        for c in &m.capabilities {
            let Some(r) = c.routing.as_ref().filter(|r| r.intents.iter().any(|i| i == label)) else { continue };
            let route = Route { component: e.id.clone(), capability: c.name.clone(), hits: vec![format!("intent {label}")] };
            if r.exclusive {
                return Some(Intent::Handoff { route });
            }
            routes.push(route);
        }
    }
    if !routes.is_empty() {
        Some(Intent::Delegate { routes })
    } else {
        None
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
            Intent::Handoff { route } => json!({"type": "handoff", "component": route.component, "capability": route.capability}),
            Intent::Greeting => json!({"type": "greeting"}),
            Intent::Instruct => json!({"type": "instruct"}),
            Intent::Unknown => json!({"type": "unknown"}),
        };
        json!({"language": self.language, "normalized": self.normalized, "intent": intent, "source": self.source, "model": self.model, "meaning": self.meaning})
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

    fn domain_entry() -> Entry {
        let m: crate::manifest::Manifest = serde_json::from_value(json!({
            "id": "x", "version": "1.0.0", "kind": "expert", "protocol": 1, "entrypoint": {"command": "x", "args": []},
            "capabilities": [{"name": "listing.extract", "description": "", "input_schema": {}, "output_schema": {},
                "routing": {"keywords": ["x"], "intents": ["listing.analyze"], "statement_only": true,
                            "quantity_units": ["م", "م2", "م²", "m", "m2", "m²", "ha", "da", "dzd", "sqm", "دج"],
                            "quantity_prefixes": ["متر", "امتار", "هكتار", "مليون", "ملايين", "مليار", "ملايير", "ملاير", "hectare", "million", "milliard", "billion", "دينار"],
                            "record_patterns": ["(?:\\+?213|0)[\\s.-]*[5-7](?:[\\s.-]*\\d){8}"],
                            "input_template": {"text": "$TEXT"}, "output_path": ""}}],
            "dependencies": {"components": [], "packages": []}, "runtime": {"language": "rust", "requires": "native"},
            "hardware": {"cpu_features": [], "gpu": "none"}, "memory": {"idle_mb": 1, "loaded_mb": 1}, "execution_modes": ["process"],
            "compatibility": {"core": "*", "os": ["windows"]}, "health": {"startup_timeout_ms": 1, "invoke_timeout_ms": 1}, "errors": {"on_crash": "restart", "max_restarts": 1}})).unwrap();
        Entry { id: "x".into(), dir: Default::default(), versions: vec!["1.0.0".into()], active: Some("1.0.0".into()), enabled: true, manifest: Some(m), problems: vec![] }
    }

    #[test]
    fn model_refines_only_when_rules_do_not_decide() {
        let dom = [domain_entry()];
        let mut u = understand("شقة صغيرة للكراء ما تفوتش 3 ملايين", &[]);
        assert!(u.needs_model(&[]));
        assert_eq!(u.source, "none");
        u.apply_model("property.search", 0.9, &[search_entry()]);
        assert!(matches!(u.intent, Intent::Handoff { .. }));
        assert_eq!(u.source, "model");

        let mut low = understand("bonjour", &[]);
        low.apply_model("greeting", 0.3, &[]);
        assert_eq!(low.intent, Intent::Unknown, "below the threshold the model is ignored");
        assert!(low.model.is_some());

        assert!(!understand("calculate 2 + 2", &[]).needs_model(&[]), "exact rules win");

        let mut calc = understand("the total of 3 times 4 please", &[]);
        calc.apply_model("calculate", 0.95, &[]);
        assert_eq!(calc.intent, Intent::Calculate { expression: "3 * 4".into() });

        // a question is never a statement-only Expert intent or a note to save: the next intent
        // is used, renormalised over what is left (0.30 / (1 - 0.65 - 0.05) = 1.0)
        let mut q = understand("le propriétaire accepte-t-il de payer en plusieurs fois ?", &dom);
        q.apply_ranked(&[("listing.analyze".into(), 0.65), ("memory.recall".into(), 0.30), ("memory.remember".into(), 0.05)], &dom);
        assert_eq!(q.intent, Intent::Recall { query: "le propriétaire accepte-t-il de payer en plusieurs fois".into() });
        assert_eq!(q.model.as_ref().unwrap()["model_top"], "listing.analyze");
        let mut stmt = understand("le propriétaire accepte de payer en plusieurs fois", &[]);
        stmt.apply_ranked(&[("memory.remember".into(), 0.65), ("memory.recall".into(), 0.30)], &[]);
        assert!(matches!(stmt.intent, Intent::Remember { .. }), "not a question: the top intent stands");

        let mut listing = understand("a nice place near the sea", &[]);
        listing.apply_model("listing.analyze", 0.9, &[]);
        assert_eq!(listing.intent, Intent::Unknown, "no listing Expert installed: nothing to delegate to");
        let mut listing_with_expert = understand("a nice place near the sea", &dom);
        listing_with_expert.apply_model("listing.analyze", 0.9, &dom);
        assert!(matches!(listing_with_expert.intent, Intent::Delegate { .. }));
    }

    /// A minimal Expert that claims searches by pattern and by intent label.
    pub(crate) fn search_entry() -> Entry {
        let m: crate::manifest::Manifest = serde_json::from_value(json!({
            "id": "real-estate", "version": "1.0.0", "kind": "expert", "protocol": 1, "entrypoint": {"command": "x", "args": []},
            "capabilities": [{"name": "property.search", "description": "", "input_schema": {}, "output_schema": {},
                "routing": {"patterns": ["^(je cherche|i'm looking for|راني نحوس علي) \\S"], "intents": ["property.search"], "exclusive": true,
                            "input_template": {"text": "$TEXT"}, "output_path": ""}}],
            "dependencies": {"components": [], "packages": []}, "runtime": {"language": "rust", "requires": "native"},
            "hardware": {"cpu_features": [], "gpu": "none"}, "memory": {"idle_mb": 1, "loaded_mb": 1}, "execution_modes": ["process"],
            "compatibility": {"core": "*", "os": ["windows"]}, "health": {"startup_timeout_ms": 1, "invoke_timeout_ms": 1}, "errors": {"on_crash": "restart", "max_restarts": 1}})).unwrap();
        Entry { id: "real-estate".into(), dir: Default::default(), versions: vec!["1.0.0".into()], active: Some("1.0.0".into()), enabled: true, manifest: Some(m), problems: vec![] }
    }

    #[test]
    fn exclusive_experts_take_requests_by_pattern() {
        let e = [search_entry()];
        for t in ["راني نحوس على شقة F3 للكراء في وهران", "Je cherche une villa à Alger", "I'm looking for land in Tlemcen"] {
            assert!(matches!(understand(t, &e).intent, Intent::Handoff { .. }), "{t}");
            assert_eq!(understand(t, &[]).intent, Intent::Unknown, "without the Expert the Core knows nothing of searches: {t}");
        }
        assert_eq!(understand("نحوس", &e).intent, Intent::Unknown, "a bare verb is not a search");
    }

    /// The commerce Expert: any text holding two numbered orders, anywhere, is taken whole.
    fn order_entry() -> Entry {
        let m: crate::manifest::Manifest = serde_json::from_value(json!({
            "id": "commerce", "version": "1.0.0", "kind": "expert", "protocol": 1, "entrypoint": {"command": "x", "args": []},
            "capabilities": [{"name": "orders.allocate", "description": "", "input_schema": {}, "output_schema": {},
                "routing": {"patterns": ["(?s)(order|طلب|request)\\s*#?\\d+\\b.*(order|طلب|request)\\s*#?\\d+\\b"], "exclusive": true,
                            "input_template": {"text": "$TEXT"}, "output_path": ""}}],
            "dependencies": {"components": [], "packages": []}, "runtime": {"language": "rust", "requires": "native"},
            "hardware": {"cpu_features": [], "gpu": "none"}, "memory": {"idle_mb": 1, "loaded_mb": 1}, "execution_modes": ["process"],
            "compatibility": {"core": "*", "os": ["windows"]}, "health": {"startup_timeout_ms": 1, "invoke_timeout_ms": 1}, "errors": {"on_crash": "restart", "max_restarts": 1}})).unwrap();
        Entry { id: "commerce".into(), dir: Default::default(), versions: vec!["1.0.0".into()], active: Some("1.0.0".into()), enabled: true, manifest: Some(m), problems: vec![] }
    }

    #[test]
    fn an_attached_table_does_not_choose_the_listing_experts() {
        // The file contains "فيلا / أرض"; the request only says "put this file in Excel".
        let mut e = domain_entry();
        e.manifest.as_mut().unwrap().capabilities[0].routing.as_mut().unwrap().keywords = vec!["فيلا".into(), "أرض".into()];
        let entries = [e];
        let request = "ضع هذا الملف في ملف اكسل على سطح المكتب";
        let combined = format!("{request}\n\n[file: listings.csv]\ntype,area,price\nفيلا,300,1200\nأرض,500,");
        assert!(matches!(understand(&combined, &entries).intent, Intent::Delegate { .. }), "the file alone matches the keywords");
        assert!(!matches!(understand_routed(&combined, request, &entries).intent, Intent::Delegate { .. }), "the request decides, not the file");
        assert!(!understand_routed(&combined, request, &entries).normalized.contains("فيلا"));
    }

    #[test]
    fn an_attachment_cannot_hand_the_request_to_an_exclusive_expert() {
        // A 25 KB KML was once handed to commerce because its order-list pattern matched
        // inside the file; the request itself never mentioned orders.
        let e = [order_entry()];
        let file = "<kml><Placemark>Order 1 — Karim 2 phones</Placemark> … <Placemark>Order 2 — Sarah 3 phones</Placemark></kml>";
        let request = "Analyse ce fichier et fais un tableur";
        let combined = format!("{request}\n\n{file}");
        assert!(matches!(understand(&combined, &e).intent, Intent::Handoff { .. }), "the file alone does match the pattern");
        assert!(!matches!(understand_routed(&combined, request, &e).intent, Intent::Handoff { .. }), "the request decides, not the file");
        // A bare order list (no attachment) is still taken whole.
        let orders = "Order 1 — Karim: 2 phones\nOrder 2 — Sarah: 3 phones";
        assert!(matches!(understand(orders, &e).intent, Intent::Handoff { .. }));
    }

    #[test]
    fn quantities() {
        let dom = [domain_entry()];
        let route = Route { component: "x".into(), capability: "listing.extract".into(), hits: vec![] };
        for t in ["ارض 300م", "ارض 2190م² في عنابة", "80 m2", "80m²", "السعر 4 مليار", "1.5 ملايير", "2 ha", "35000 دج", "مساحة 210 مترين"] {
            assert!(has_quantity_for(&text::normalize(t), &[route.clone()], &dom), "{t}");
        }
        for t in ["شقة f3", "r+1", "0661234567", "3 غرف", "2 mai", "4x4"] {
            assert!(!has_quantity_for(&text::normalize(t), &[route.clone()], &dom), "{t}");
        }
        assert!(!has_quantity_for(&text::normalize("ارض 300م"), &[route], &[]), "no Expert units declared");
    }

    #[test]
    fn clear_listings_skip_the_model() {
        let dom = [domain_entry()];
        let route = |hits: &[&str]| Route { component: "x".into(), capability: "listing.extract".into(), hits: hits.iter().map(|h| h.to_string()).collect() };
        let mut u = understand("منزل للبيع في متليلي، مساحة 210 متر مربع", &dom);
        u.intent = Intent::Delegate { routes: vec![route(&["للبيع", "منزل"])] };
        assert!(u.is_clear_statement(&dom) && !u.needs_model(&dom), "a quantity is clear evidence");
        let mut s = understand("نبغي نكري شقة F3 قريبة من الجامعة", &dom);
        s.intent = Intent::Delegate { routes: vec![route(&["شقة", "f3"])] };
        assert!(s.needs_model(&dom), "two keywords and no quantity: ask the model");
        let mut three = understand("فيلا للبيع بعقد موثق", &dom);
        three.intent = Intent::Delegate { routes: vec![route(&["فيلا", "للبيع"]), route(&["فيلا", "عقد"])] };
        assert!(!three.needs_model(&dom), "3 distinct keywords across routes");
        let mut q = understand("Is there a duplex for sale near the airport, 200 m2?", &dom);
        q.intent = Intent::Delegate { routes: vec![route(&["duplex", "for sale", "m2"])] };
        assert!(q.needs_model(&dom), "questions always go to the model");
    }

    #[test]
    fn unknown_without_matching_expert() {
        assert_eq!(intent("tell me a story about dragons"), Intent::Unknown);
        assert_eq!(intent(""), Intent::Unknown);
        assert_eq!(intent("remember"), Intent::Unknown);
    }
}

#[cfg(test)]
mod task_tests {
    use super::*;

    #[test]
    fn instructions_and_order_lists_are_not_listings() {
        assert_eq!(understand("صنف هذه الرسائل حسب الموضوع", &[]).intent, Intent::Instruct);
        assert_eq!(understand("Translate to French: the flat is free next week", &[]).intent, Intent::Instruct);
        // a bare verb with nothing after it is not a task
        assert_eq!(understand("لخص", &[]).intent, Intent::Unknown);
        // listings and the Core's own intents are unchanged
        assert_eq!(understand("فيلا R+1 للبيع 300م", &[]).intent, Intent::Unknown);
        assert_eq!(understand("calculate 2 + 2", &[]).intent, Intent::Calculate { expression: "2 + 2".into() });
    }
}
