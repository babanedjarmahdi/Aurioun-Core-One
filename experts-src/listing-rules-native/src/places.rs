//! Place recognition of listing-rules 2.1.0: every Algerian wilaya and commune (official
//! division) plus known neighbourhoods, matched as whole words.
//!
//! - Longest names first, without overlap: "بئر مراد رايس" is one place, never "مراد".
//! - A one-letter Arabic preposition written onto the name is accepted ("ببريان", "لوهران").
//! - Names that are also first names or everyday words ("مراد", "سور", "الخميس") count only
//!   after a location cue ("في", "بلدية", "ناحية"...) or right after another place.
//! - When the text names a wilaya, only places of that wilaya are kept ("في الجزائر العاصمة
//!   (حي النصر)" is not the commune of El Nasr elsewhere).
//! - The most specific place wins (neighbourhood, then commune, then wilaya); its wilaya is
//!   reported too. A commune name shared by several wilayas, with no wilaya in the text,
//!   gives the name without a wilaya.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Neighborhood = 0,
    Commune = 1,
    Wilaya = 2,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Neighborhood => "neighborhood",
            Level::Commune => "commune",
            Level::Wilaya => "wilaya",
        }
    }
}

struct Place {
    name: String,
    level: Level,
    wilaya: String, // wilaya code
    needs_cue: bool,
}

pub struct Places {
    places: Vec<Place>,
    index: HashMap<String, Vec<usize>>, // normalised name (tokens joined by ' ') -> places
    max_tokens: usize,
    cues: HashSet<String>,
    wilaya_names: HashMap<String, String>, // code -> canonical Arabic name
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub location: String,
    pub wilaya: Option<String>,
    pub level: Level,
}

/// Normalisation shared by names and text: Arabic diacritics and tatweel removed, alif /
/// taa marbuta / alif maksura unified, Latin accents removed, lower case, punctuation to
/// spaces, Arabic-Indic digits kept as they are (they never occur in names).
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = match c {
            '\u{064B}'..='\u{0652}' | '\u{0640}' => continue,
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'À' | 'Á' | 'Â' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'î' | 'ï' | 'í' | 'Î' | 'Ï' => 'i',
            'ô' | 'ö' | 'ó' | 'Ô' | 'Ö' => 'o',
            'ù' | 'û' | 'ü' | 'ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            c => c,
        };
        if c.is_alphanumeric() || c == '_' {
            out.extend(c.to_lowercase());
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A normalised name and, for Arabic names of several words, the same name with / without
/// the article on its first word: the official "برج البحري" is written "البرج البحري" too.
fn variants(key: &str) -> Vec<String> {
    if key.is_empty() {
        return vec![];
    }
    let mut out = vec![key.to_string()];
    let (first, rest) = key.split_once(' ').unwrap_or((key, ""));
    if !rest.is_empty() && first.chars().next().is_some_and(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) {
        match first.strip_prefix("ال") {
            Some(bare) if bare.chars().count() >= 2 => out.push(format!("{bare} {rest}")),
            Some(_) => {}
            None => out.push(format!("ال{first} {rest}")),
        }
    }
    out
}

/// One-letter Arabic prepositions / conjunctions written onto a word.
fn strip_prefix(tok: &str) -> Option<&str> {
    let mut it = tok.chars();
    let first = it.next()?;
    let rest = it.as_str();
    (matches!(first, 'و' | 'ب' | 'ل' | 'ف' | 'ك') && rest.chars().count() >= 3).then_some(rest)
}

impl Places {
    pub fn from_json(text: &str) -> Result<Places, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("places.json: {e}"))?;
        let s = |x: &Value| x.as_str().unwrap_or("").trim().to_string();
        let list = |k: &str| v[k].as_array().cloned().ok_or(format!("places.json: no {k}"));
        let mut places = Vec::new();
        let mut index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut add = |names: Vec<String>, place: Place, places: &mut Vec<Place>| {
            let id = places.len();
            places.push(place);
            for n in names {
                for key in variants(&normalize(&n)) {
                    let ids = index.entry(key).or_default();
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        };
        let aliases = |x: &Value| -> Vec<String> { x.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect() };
        let mut wilaya_names = HashMap::new();
        for w in list("wilayas")? {
            let (code, name) = (s(&w["code"]), s(&w["name_ar"]));
            wilaya_names.insert(code.clone(), name.clone());
            let mut names = vec![name.clone(), s(&w["name_fr"])];
            names.extend(aliases(&w["aliases"]));
            add(names, Place { name, level: Level::Wilaya, wilaya: code, needs_cue: false }, &mut places);
        }
        for c in list("communes")? {
            let name = s(&c["name_ar"]);
            let mut names = vec![name.clone(), s(&c["name_fr"])];
            names.extend(aliases(&c["aliases"]));
            let needs_cue = c["needs_cue"].as_bool().unwrap_or(false);
            add(names, Place { name, level: Level::Commune, wilaya: s(&c["wilaya_code"]), needs_cue }, &mut places);
        }
        for n in list("neighborhoods")? {
            let name = s(&n["name_ar"]);
            let mut names = vec![name.clone()];
            names.extend(aliases(&n["aliases"]));
            add(names, Place { name, level: Level::Neighborhood, wilaya: s(&n["wilaya_code"]), needs_cue: false }, &mut places);
        }
        let max_tokens = index.keys().map(|k| k.split(' ').count()).max().unwrap_or(1);
        let cues = v["cues"].as_array().into_iter().flatten().filter_map(Value::as_str).map(normalize).collect();
        Ok(Places { places, index, max_tokens, cues, wilaya_names })
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// Every place mentioned, left to right: (token position, candidate place ids, named
    /// explicitly as a commune: "بلدية X", "commune de X").
    fn mentions(&self, text: &str) -> Vec<(usize, Vec<usize>, bool)> {
        let norm = normalize(text);
        let toks: Vec<&str> = norm.split(' ').filter(|t| !t.is_empty()).collect();
        let mut out: Vec<(usize, Vec<usize>, bool)> = Vec::new();
        let mut last_end = usize::MAX; // token index just after the previous place
        let mut i = 0;
        while i < toks.len() {
            let mut hit: Option<(usize, &Vec<usize>, bool)> = None;
            for len in (1..=self.max_tokens.min(toks.len() - i)).rev() {
                let key = toks[i..i + len].join(" ");
                if let Some(ids) = self.index.get(&key) {
                    hit = Some((len, ids, false));
                    break;
                }
                if let Some(rest) = strip_prefix(toks[i]) {
                    let key = std::iter::once(rest).chain(toks[i + 1..i + len].iter().copied()).collect::<Vec<_>>().join(" ");
                    if let Some(ids) = self.index.get(&key) {
                        hit = Some((len, ids, true));
                        break;
                    }
                }
            }
            if let Some((len, ids, prefixed)) = hit {
                let cued = !prefixed && i > 0 && (self.cues.contains(toks[i - 1]) || last_end == i);
                let keep: Vec<usize> = ids.iter().copied().filter(|&id| !self.places[id].needs_cue || cued).collect();
                if !keep.is_empty() {
                    let explicit = !prefixed
                        && i > 0
                        && (toks[i - 1] == "بلديه" || toks[i - 1] == "commune" || (i > 1 && toks[i - 1] == "de" && toks[i - 2] == "commune"));
                    out.push((i, keep, explicit));
                    last_end = i + len;
                    i += len;
                    continue;
                }
            }
            i += 1;
        }
        out
    }

    /// The most specific place in `text`, with its wilaya.
    pub fn find(&self, text: &str) -> Option<Found> {
        let mentions = self.mentions(text);
        let named: HashSet<&str> = mentions.iter().flat_map(|(_, ids, _)| ids).filter(|&&id| self.places[id].level == Level::Wilaya).map(|&id| self.places[id].wilaya.as_str()).collect();
        // (level, not explicit, mention order, place ids): the most specific level wins, then
        // a commune named with "بلدية", then the first mention.
        let mut best: Option<(Level, bool, usize, Vec<usize>)> = None;
        for (order, (_, ids, explicit)) in mentions.iter().enumerate() {
            let ids: Vec<usize> = ids
                .iter()
                .copied()
                // a named wilaya rules out places elsewhere
                .filter(|&id| named.is_empty() || named.contains(self.places[id].wilaya.as_str()))
                // a name that is also a word or a first name needs "بلدية" or its own wilaya
                .filter(|&id| !self.places[id].needs_cue || *explicit || named.contains(self.places[id].wilaya.as_str()))
                .collect();
            // A name that is also a wilaya's ("غرداية", "وهران") means the wilaya: its capital
            // commune shares the name, so it says nothing more specific.
            let level = if ids.iter().any(|&id| self.places[id].level == Level::Wilaya) {
                Level::Wilaya
            } else {
                match ids.iter().map(|&id| self.places[id].level).min() {
                    Some(l) => l,
                    None => continue,
                }
            };
            let ids: Vec<usize> = ids.into_iter().filter(|&id| self.places[id].level == level).collect();
            let key = (level, !explicit, order);
            if best.as_ref().is_none_or(|b| key < (b.0, b.1, b.2)) {
                best = Some((level, !explicit, order, ids));
            }
        }
        let (level, _, _, ids) = best?;
        let place = &self.places[ids[0]];
        let codes: HashSet<&str> = ids.iter().map(|&id| self.places[id].wilaya.as_str()).collect();
        let wilaya = (codes.len() == 1).then(|| self.wilaya_names.get(place.wilaya.as_str()).cloned()).flatten();
        Some(Found { location: place.name.clone(), wilaya, level })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places::from_json(include_str!("../assets/places.json")).unwrap()
    }

    fn find(p: &Places, t: &str) -> (String, Option<String>, &'static str) {
        let f = p.find(t).unwrap_or(Found { location: "-".into(), wilaya: None, level: Level::Wilaya });
        (f.location, f.wilaya, if p.find(t).is_some() { f.level.name() } else { "-" })
    }

    #[test]
    fn most_specific_place_and_its_wilaya() {
        let p = places();
        assert_eq!(find(&p, "للبيع أرض 100م في غرداية بريان، السعر 900 مليون. العقد مسجل."), ("بريان".into(), Some("غرداية".into()), "commune"));
        assert_eq!(find(&p, "ارض ببريان 300م"), ("بريان".into(), Some("غرداية".into()), "commune"));
        assert_eq!(find(&p, "Villa à vendre à Berriane"), ("بريان".into(), Some("غرداية".into()), "commune"));
        assert_eq!(find(&p, "شقة في وهران"), ("وهران".into(), Some("وهران".into()), "wilaya"));
        assert_eq!(find(&p, "فيلا في الجزائر العاصمة حيدرة"), ("حيدرة".into(), Some("الجزائر العاصمة".into()), "commune"));
        assert_eq!(find(&p, "منزل في غرداية (حي صالوحة)").0, "حي صالوحة");
        assert_eq!(find(&p, "ارض ناحية زلفانة 4 هكتار"), ("زلفانة".into(), Some("غرداية".into()), "commune"));
    }

    #[test]
    fn longest_names_and_no_overlap() {
        let p = places();
        assert_eq!(find(&p, "محل في بئر مراد رايس").0, "بئر مراد رايس");
        // official "برج البحري", written with the article
        assert_eq!(find(&p, "محل ناحية البرج البحري 20م"), ("برج البحري".into(), Some("الجزائر العاصمة".into()), "commune"));
    }

    #[test]
    fn first_names_and_everyday_words_need_a_cue() {
        let p = places();
        assert!(p.find("160م سليم رمضان 0667158204").is_none(), "a first name is not a place");
        assert!(p.find("لا تنس ان الموعد يوم الخميس").is_none());
        assert!(p.find("ارض محوطة بسور").is_none());
        assert!(p.find("بنيان للهدم").is_none());
        assert!(p.find("ارض في سور").is_none(), "a common word needs بلدية or its wilaya");
        assert_eq!(find(&p, "ارض بلدية سور").0, "سور");
        assert!(p.find("محل ناحية البرج").is_none());
    }

    #[test]
    fn a_named_wilaya_rules_out_places_elsewhere() {
        let p = places();
        // "حي النصر" is a quarter of Algiers here, not a commune of another wilaya
        assert_eq!(find(&p, "فيلا في الجزائر العاصمة (حي النصر)"), ("الجزائر العاصمة".into(), Some("الجزائر العاصمة".into()), "wilaya"));
    }

    #[test]
    fn an_explicit_commune_wins_among_communes() {
        let p = places();
        assert_eq!(find(&p, "شقة في الجزائر العاصمة (بوشاوي) تقع بـ بوشاوي بلدية حيدرة").0, "حيدرة");
    }

    #[test]
    fn ambiguous_commune_without_wilaya() {
        let p = places();
        let f = p.find("ارض في عين الترك").unwrap();
        assert_eq!(f.location, "عين الترك");
        assert_eq!(f.wilaya, None, "Ain El Turk exists in Oran and Bouira");
        assert_eq!(p.find("ارض في عين الترك وهران").unwrap().wilaya.as_deref(), Some("وهران"));
    }
}
