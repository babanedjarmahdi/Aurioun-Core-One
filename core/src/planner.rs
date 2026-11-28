//! Planner: turn one request that asks for several things into dependent steps.
//!
//! "حلل هذا الإعلان … ثم سجله واحسب سعر المتر" becomes
//!   s1  analyse the listing           (Experts)
//!   s2  remember it                   depends on s1 (the note carries s1's fields)
//!   s3  price per m²                  depends on s1 (price and area come from s1)
//! s2 and s3 run in parallel once s1 is done.
//!
//! Everything here is deterministic and conservative. A request is split only at explicit
//! sequencing words ("then", "puis", "ثم") or at "and / et / و" directly followed by a
//! request verb ("and remember…", "واحسب…"), so ordinary listing text is never cut. A
//! clause becomes a dependent step only when it clearly refers to an earlier listing or
//! search ("save it", "سجلها", "prix au m²", "price * 1.1"); otherwise it is answered on
//! its own.

use crate::logic;
use crate::text;

#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    /// Understood and answered on its own.
    Ask,
    /// Save the earlier listing / search, with the fields the Experts extracted.
    RememberFrom,
    /// A calculation an Expert declares (`derived` in its manifest), on the earlier result.
    Derived(usize),
    /// An expression that names fields of the earlier result ("price * 1.1").
    CalculateFrom,
}

impl StepKind {
    pub fn name(&self) -> &'static str {
        match self {
            StepKind::Ask => "ask",
            StepKind::RememberFrom => "remember_from",
            StepKind::Derived(_) => "derived",
            StepKind::CalculateFrom => "calculate_from",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub index: usize,
    pub text: String,
    pub kind: StepKind,
    pub depends_on: Vec<usize>,
    /// 0 for steps with no dependency; steps of the same level run in parallel.
    pub level: usize,
}

const PUNCT: &[char] = &[',', '.', ';', ':', '!', '?', '؟', '،', '؛', '"', '\'', '«', '»', '(', ')'];

fn norm(t: &str) -> String {
    text::normalize(t).trim_matches(|c: char| PUNCT.contains(&c)).to_string()
}

/// Always a boundary (longest first).
const SEQUENCE: &[&[&str]] = &[
    &["and", "then"], &["and", "after", "that"], &["after", "that"], &["then"],
    &["et", "puis"], &["et", "ensuite"], &["puis"], &["ensuite"], &["après", "ça"], &["apres", "ca"],
    &["و", "بعدها"], &["وبعدها"], &["بعدها"], &["ثم"], &["من", "بعد"], &["ومن", "بعد"],
];
const CONJUNCTIONS: &[&str] = &["and", "et", "و", "also", "aussi", "كذلك"];

/// A clause that starts with one of these is a request of its own.
const STARTERS: &[&str] = &[
    "remember", "note that", "note it", "note this", "save it", "save this", "keep it", "calculate", "compute", "recall",
    "what do you know", "how much",
    "retiens", "note que", "note-la", "notez", "mémorise", "memorise", "enregistre", "calcule", "calculez", "calculer",
    "combien", "rappelle-moi", "rappelle moi", "que sais-tu",
    "تذكر", "تذكرها", "تذكره", "احفظ", "احفظها", "احفظه", "سجل", "سجلها", "سجله", "احسب", "احسبلي", "احسب لي",
    "ذكرني", "شحال",
];

fn starts_request(next: &[String], vocab: &Vocab) -> bool {
    let joined = next.iter().take(5).cloned().collect::<Vec<_>>().join(" ");
    let is_compound = |head: &str| {
        next.get(1).is_some_and(|n| {
            vocab
                .non_starter_compounds
                .iter()
                .any(|(w, after)| w == head && after.iter().any(|a| n.starts_with(a)))
        })
    };
    STARTERS
        .iter()
        .chain(REMEMBER_REF)
        .copied()
        .map(text::normalize)
        .chain(vocab.derived.iter().flat_map(|d| d.phrases.iter().map(|p| text::normalize(p))))
        .chain(vocab.follow_phrases.iter().cloned())
        .any(|s| {
            let boundary = joined == s || joined.starts_with(&format!("{s} ")) || joined.starts_with(&format!("{s}-"));
            boundary && !is_compound(&s)
        })
}

/// Split a request into clauses using built-in starters (`Vocab::default()`).
pub fn split(request: &str) -> Vec<String> {
    split_with(request, &Vocab::default())
}

/// Split a request into clauses using both built-in request verbs and Expert manifest vocab.
pub fn split_with(request: &str, vocab: &Vocab) -> Vec<String> {
    // Multiline records belong together unless a line itself starts with a request starter.
    let mut segments: Vec<String> = Vec::new();
    for part in request.split(['\n', ';', '؛']) {
        let norms: Vec<String> = part.split_whitespace().map(norm).collect();
        match segments.last_mut() {
            Some(last) if !starts_request(&norms, vocab) => {
                last.push('\n');
                last.push_str(part);
            }
            _ => segments.push(part.to_string()),
        }
    }
    let mut out = Vec::new();
    for part in &segments {
        let toks: Vec<&str> = part.split_whitespace().collect();
        let norms: Vec<String> = toks.iter().map(|t| norm(t)).collect();
        let mut cur: Vec<String> = Vec::new();
        let flush = |cur: &mut Vec<String>, out: &mut Vec<String>| {
            let c = cur.join(" ");
            let c = c.trim().trim_end_matches([',', '،']).trim();
            if c.chars().any(|ch| ch.is_alphanumeric()) {
                out.push(c.to_string());
            }
            cur.clear();
        };
        let mut i = 0;
        while i < toks.len() {
            if let Some(k) = SEQUENCE
                .iter()
                .find(|seq| norms.len() - i >= seq.len() && seq.iter().zip(&norms[i..]).all(|(a, b)| text::normalize(a) == *b) && starts_request(&norms[i + seq.len()..], vocab))
                .map(|s| s.len())
            {
                flush(&mut cur, &mut out);
                i += k;
                continue;
            }
            if !cur.is_empty() && CONJUNCTIONS.contains(&norms[i].as_str()) && starts_request(&norms[i + 1..], vocab) {
                flush(&mut cur, &mut out);
                i += 1;
                continue;
            }
            // Arabic "و" written onto the verb: "واحسب", "وسجلها".
            if !cur.is_empty() && norms[i].starts_with('و') && norms[i].chars().count() > 2 {
                let mut next = vec![norms[i]['و'.len_utf8()..].to_string()];
                next.extend(norms[i + 1..].iter().cloned());
                if starts_request(&next, vocab) {
                    flush(&mut cur, &mut out);
                    cur.push(toks[i].strip_prefix('و').unwrap_or(&next[0]).to_string());
                    i += 1;
                    continue;
                }
            }
            cur.push(toks[i].to_string());
            i += 1;
        }
        flush(&mut cur, &mut out);
    }
    out
}

const REMEMBER_REF: &[&str] = &[
    "remember it", "remember this", "save it", "save this",
    "note it", "note this", "keep it", "keep this",
    "retiens-la", "retiens la", "retiens-le", "retiens le", "retiens ça", "retiens ca", "enregistre-la", "enregistre la",
    "enregistre-le", "enregistre le", "enregistre ça", "note-la", "note-le", "mémorise-la", "memorise-la", "garde-la", "garde la",
    "سجلها", "سجله", "احفظها", "احفظه", "تذكرها", "تذكره", "سجل هذا", "سجل هذه", "احفظ هذا", "احفظ هذه", "تذكر هذا",
    "سجلها في الذاكرة", "احفظها في الذاكرة",
];

pub fn is_remember_ref(clause: &str) -> bool {
    is_remember_ref_with(clause, &Vocab::default())
}

pub fn is_remember_ref_with(clause: &str, vocab: &Vocab) -> bool {
    let n = norm(clause);
    REMEMBER_REF.iter().any(|r| text::normalize(r) == n) || vocab.follow_phrases.iter().any(|p| p == &n)
}

/// What the installed Experts declare: derived calculations, field words, follow-up phrases
/// and non-starter compound noun pairs. The planner holds no domain vocabulary of its own.
#[derive(Debug, Clone, Default)]
pub struct Vocab {
    pub derived: Vec<crate::manifest::Derived>,
    pub field_words: Vec<(String, String)>,
    pub follow_phrases: Vec<String>,
    pub non_starter_compounds: Vec<(String, Vec<String>)>,
}

impl Vocab {
    pub fn from_entries(entries: &[crate::registry::Entry]) -> Vocab {
        let mut v = Vocab::default();
        for m in entries.iter().filter(|e| e.usable()).filter_map(|e| e.manifest.as_ref()) {
            v.derived.extend(m.derived.iter().cloned());
            v.field_words.extend(m.field_words.iter().map(|(w, f)| (text::normalize(w), f.clone())));
            v.follow_phrases.extend(m.follow_phrases.iter().map(|p| text::normalize(p)));
            v.non_starter_compounds.extend(
                m.non_starter_compounds
                    .iter()
                    .map(|(head, afters)| (text::normalize(head), afters.iter().map(|a| text::normalize(a)).collect())),
            );
        }
        v
    }

    /// Which declared calculation a clause asks for.
    pub fn derived_of(&self, clause: &str) -> Option<usize> {
        let n = text::normalize(clause);
        self.derived.iter().position(|d| d.phrases.iter().any(|p| text::contains_phrase(&n, &text::normalize(p))))
    }
}

/// Replace field words by values from `lookup`. Returns None when the clause names no
/// field; Err(field) when a named field has no value.
pub fn substitute(clause: &str, vocab: &Vocab, lookup: impl Fn(&str) -> Option<String>) -> Option<Result<String, String>> {
    let mut used = false;
    let mut out = Vec::new();
    for tok in clause.split_whitespace() {
        let n = norm(tok);
        match vocab.field_words.iter().find(|(w, _)| *w == n) {
            Some((_, field)) => {
                used = true;
                match lookup(field) {
                    Some(v) => out.push(v),
                    None => return Some(Err(field.clone())),
                }
            }
            None => out.push(tok.to_string()),
        }
    }
    used.then(|| Ok(out.join(" ")))
}

/// A clause that computes something from fields of an earlier result.
pub fn is_field_calculation(clause: &str, vocab: &Vocab) -> bool {
    matches!(substitute(clause, vocab, |_| Some("7".into())), Some(Ok(s)) if logic::find_expression(&s).is_some())
}

/// Build the plan. `intents[i]` is the understood intent type of clause i ("delegate",
/// "search", "remember", ...); listings and searches are what later clauses refer to.
pub fn build(clauses: &[String], intents: &[&str], vocab: &Vocab) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    let mut last_source: Option<usize> = None;
    for (i, c) in clauses.iter().enumerate() {
        // "save it" and "price per m²" only make sense about an earlier listing; without
        // one they become steps with no dependency, which abstain and say why (rather
        // than letting the intent model guess what "it" is).
        let kind = if is_remember_ref_with(c, vocab) {
            StepKind::RememberFrom
        } else if let Some(d) = vocab.derived_of(c) {
            StepKind::Derived(d)
        } else if last_source.is_some() && is_field_calculation(c, vocab) {
            StepKind::CalculateFrom
        } else {
            StepKind::Ask
        };
        let depends_on = match (&kind, last_source) {
            (StepKind::Ask, _) | (_, None) => vec![],
            (_, Some(d)) => vec![d],
        };
        let level = depends_on.iter().map(|&d| steps[d].level + 1).max().unwrap_or(0);
        if kind == StepKind::Ask && matches!(intents.get(i), Some(&"delegate") | Some(&"handoff")) {
            last_source = Some(i);
        }
        steps.push(Step { index: i, text: c.clone(), kind, depends_on, level });
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vocab {
        let f = |w: &str, f: &str| (text::normalize(w), f.to_string());
        Vocab {
            derived: vec![crate::manifest::Derived { name: "price_per_m2".into(), phrases: vec!["price per m2".into(), "سعر المتر".into(), "prix au m2".into()],
                                                     expression: "price_in_million * 10000 / area_m2".into(), unit: "DA/m²".into() }],
            field_words: vec![f("price", "price_in_million"), f("prix", "price_in_million"), f("السعر", "price_in_million"), f("area", "area_m2")],
            follow_phrases: vec![text::normalize("سجل هذا الإعلان")],
            non_starter_compounds: vec![("سجل".into(), vec!["عقاري".into(), "تجاري".into(), "مدني".into()])],
        }
    }

    #[test]
    fn single_requests_and_listings_are_not_split() {
        let v = vocab();
        for t in [
            "فيلا للبيع R+1 مساحة 300م في بئر الجير و سجل عقاري",
            "Villa à vendre avec jardin et garage, 3 milliards",
            "a house with a garden and a pool in Oran",
            "remember that the client prefers Oran",
            "calculate 2 + 2",
        ] {
            assert_eq!(split_with(t, &v).len(), 1, "{t}: {:?}", split_with(t, &v));
        }
    }

    #[test]
    fn splits_at_sequence_words_and_request_verbs() {
        assert_eq!(split("analyse: villa 300 m² à Oran 4 milliards, puis retiens-la"), vec!["analyse: villa 300 m² à Oran 4 milliards", "retiens-la"]);
        assert_eq!(split("Villa 300 m2 in Oran for 4000 million and then save it and calculate the price per m2"),
                   vec!["Villa 300 m2 in Oran for 4000 million", "save it", "calculate the price per m2"]);
        assert_eq!(split("فيلا للبيع 300م السعر 4 ملايير ثم سجلها واحسب سعر المتر"),
                   vec!["فيلا للبيع 300م السعر 4 ملايير", "سجلها", "احسب سعر المتر"]);
        assert_eq!(split("calculate 3 * 4; remember that Oran is sunny"), vec!["calculate 3 * 4", "remember that Oran is sunny"]);
        assert_eq!(split("calculate 3 * 4\nremember that Oran is sunny"), vec!["calculate 3 * 4", "remember that Oran is sunny"]);
    }

    #[test]
    fn listings_written_on_several_lines_stay_one_request() {
        for t in [
            "منزل 90م\nعقد مسجل\nطالب 350 مليون\nمبادلة مع منزل و زيادة 100 مليون",
            "للكراء م60 \n كراج للكراء \n 2ملاين للشهر قابل للتفاوض\n0696995020",
            "Villa à vendre\nsurface 300 m²; livret foncier\nprix 4 milliards",
            "ارض ناحية قاردباش فيها 100م | عقد بوتكي | بيع الارض هده اولا ثم الكراج",
            "قطعة أرض 300 متر، الإعلان يقول متوفرة وبعدها يقول تم البيع",
        ] {
            assert_eq!(split(t).len(), 1, "{t:?}: {:?}", split(t));
        }
        assert_eq!(split_with("ارض للبيع\nسجل عقاري", &vocab()).len(), 1);
        // a later line that is a request of its own still splits
        assert_eq!(split("فيلا للبيع\n300م السعر 4 ملايير\nسجلها").len(), 2);
    }

    #[test]
    fn later_clauses_depend_on_the_listing_they_refer_to() {
        let clauses: Vec<String> = ["villa 300 m2 4000 million", "save it", "calculate the price per m2", "price * 1.1", "calculate 2 + 2"]
            .iter().map(|s| s.to_string()).collect();
        let plan = build(&clauses, &["delegate", "remember", "unknown", "unknown", "calculate"], &vocab());
        let kinds: Vec<_> = plan.iter().map(|s| (s.kind.clone(), s.depends_on.clone(), s.level)).collect();
        assert_eq!(kinds, vec![
            (StepKind::Ask, vec![], 0),
            (StepKind::RememberFrom, vec![0], 1),
            (StepKind::Derived(0), vec![0], 1),
            (StepKind::CalculateFrom, vec![0], 1),
            (StepKind::Ask, vec![], 0),
        ]);
    }

    #[test]
    fn references_without_an_earlier_listing_have_no_dependency() {
        let clauses: Vec<String> = ["calculate 2 + 2", "save it", "price * 2"].iter().map(|s| s.to_string()).collect();
        let plan = build(&clauses, &["calculate", "remember", "unknown"], &vocab());
        assert_eq!(plan[1].kind, StepKind::RememberFrom);
        assert!(plan[1].depends_on.is_empty());
        assert_eq!(plan[2].kind, StepKind::Ask, "a field calculation with no source is an ordinary request");
    }

    #[test]
    fn field_substitution() {
        let look = |f: &str| match f { "price_in_million" => Some("4000".to_string()), "area_m2" => Some("300".to_string()), _ => None };
        let v = vocab();
        assert_eq!(substitute("price / area", &v, look), Some(Ok("4000 / 300".into())));
        assert_eq!(substitute("السعر ضرب 2", &v, look), Some(Ok("4000 ضرب 2".into())));
        assert_eq!(substitute("price / area", &v, |_| None), Some(Err("price_in_million".into())));
        assert_eq!(substitute("2 + 2", &v, look), None);
        assert!(is_field_calculation("prix fois 1.1", &v));
        assert!(!is_field_calculation("le prix est bon", &v));
        assert!(!is_field_calculation("prix fois 1.1", &Vocab::default()), "without an Expert the Core knows no fields");
    }
}
