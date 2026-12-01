//! 2.3.0: the agency's vocabulary as data (`lexicon/real-estate/*.json`, installed as
//! `model/property-types.json` and `model/prices.json`), not code.
//!
//! - Property type: the word the record uses, as written ("جنان" stays جنان, not مزرعة).
//!   Construction stages (بلاطفورم, كركاس, سومي فيني, سومي فيني افونسي) win over a plain
//!   house word; two units sold together give a composite ("منزل + كراج"). Weak variants
//!   (دار, حوش, فيني, قطعة) count only when no other type word is present.
//! - Prices: the price after "اخر كلام" wins over "طالب", which wins over "عطاو"; every other
//!   stated price is a note. Per-m² shorthand: one digit = millions of centimes
//!   ("4 للمتر" = 40,000 DZD), two or three digits = thousands of DZD ("33 للمتر" = 33,000).

use crate::normalize_arabic_letters;
use regex::Regex;
use serde_json::Value;

/// One property type of the lexicon.
struct Type {
    id: String,
    label: &'static str,
    group: String,
    strong: Option<Regex>,
    weak: Option<Regex>,
}

pub struct Lexicon {
    types: Vec<Type>,
    stages: Vec<String>,                  // stage_next chain, in order
    composites: Vec<(&'static str, Vec<String>)>,
    kinds: Vec<(Regex, &'static str, Option<u64>)>, // price word, kind, priority (None = note)
    /// Algeria-only colloquial price notes ("على باب الله", "قابل للتفاوض"): the words the
    /// agency writes instead of a number. Data of the Algerian lexicon (prices.json).
    colloquial: Vec<(Regex, String)>,
    per_meter_millions: Regex,
    per_hectare: Regex,
    per_month: Regex,
    price_before: Regex,
    phone: Regex,
}

/// A regex matching any of `words` as whole words on normalised text (longest first).
fn words_regex(words: &[String]) -> Option<Regex> {
    let mut w: Vec<String> = words.iter().map(|v| normalize_arabic_letters(&v.to_lowercase())).filter(|v| !v.is_empty()).collect();
    if w.is_empty() {
        return None;
    }
    w.sort_by_key(|v| std::cmp::Reverse(v.chars().count()));
    w.dedup();
    let alts: Vec<String> = w.iter().map(|v| regex::escape(v).replace(' ', r"\s*")).collect();
    // Arabic glues "و" (and), "ال" (the) and "ب" (with) onto the word: "وابارتمون", "الفيلا".
    Regex::new(&format!(r"(?i)(?:^|[^\p{{L}}\p{{N}}])(?:وال|بال|ال|و|ب)?({})(?:[^\p{{L}}\p{{N}}]|$)", alts.join("|"))).ok()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// Every whole-word match of `re`: (start, end) of the word itself.
fn spans(re: &Regex, text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= text.len() {
        let Some(c) = re.captures_at(text, pos) else { break };
        let m = c.get(1).unwrap();
        out.push((m.start(), m.end()));
        // resume at the end of the word (the trailing boundary may start the next match)
        pos = m.end().max(pos + 1);
        while !text.is_char_boundary(pos) && pos < text.len() {
            pos += 1;
        }
    }
    out
}

/// Prices found by [`Lexicon::prices`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prices {
    pub total: Option<f64>,      // millions of centimes
    pub per_meter: Option<f64>,  // DZD per m²
    pub kind: Option<&'static str>,
    pub plausible: Option<bool>,
    pub notes: Vec<(&'static str, f64, &'static str)>, // (kind, value, "total" | "per_meter")
}

impl Lexicon {
    pub fn from_json(types_json: &str, prices_json: &str) -> Result<Lexicon, String> {
        let t: Value = serde_json::from_str(types_json).map_err(|e| format!("property-types.json: {e}"))?;
        let p: Value = serde_json::from_str(prices_json).map_err(|e| format!("prices.json: {e}"))?;
        let mut types = Vec::new();
        for e in t["types"].as_array().ok_or("property-types.json: no types")? {
            let mut strong = strings(&e["variants"]);
            strong.push(e["label"].as_str().unwrap_or_default().to_string());
            types.push(Type {
                id: e["id"].as_str().unwrap_or_default().to_string(),
                label: leak(e["label"].as_str().unwrap_or_default()),
                group: e["group"].as_str().unwrap_or_default().to_string(),
                strong: words_regex(&strong),
                weak: words_regex(&strings(&e["weak_variants"])),
            });
        }
        // the construction chain: follow stage_next from the type nothing points to
        let next: Vec<(String, String)> = t["relations"].as_array().into_iter().flatten()
            .filter(|r| r["rel"] == "stage_next")
            .map(|r| (r["from"].as_str().unwrap_or_default().to_string(), r["to"].as_str().unwrap_or_default().to_string()))
            .collect();
        let mut stages = Vec::new();
        if let Some((start, _)) = next.iter().find(|(f, _)| !next.iter().any(|(_, to)| to == f)) {
            let mut cur = start.clone();
            while let Some((_, to)) = next.iter().find(|(f, _)| *f == cur) {
                stages.push(to.clone());
                cur = to.clone();
            }
        }
        let composites = t["composites"].as_array().into_iter().flatten()
            .map(|c| (leak(c["label"].as_str().unwrap_or_default()), strings(&c["parts"])))
            .collect();
        let mut kinds = Vec::new();
        for k in p["price_kinds"].as_array().ok_or("prices.json: no price_kinds")? {
            let words: Vec<String> = k["word"].as_str().unwrap_or_default().split('/').map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect();
            let alts: Vec<String> = words.iter().map(|w| regex::escape(&normalize_arabic_letters(w)).replace(' ', r"\s*")).collect();
            // a word and its suffixed forms ("طالب", "طالبين"; "عطاو", "عطاولو")
            let re = Regex::new(&format!(r"(?:^|[^\p{{L}}\p{{N}}])(?:{})\p{{L}}*", alts.join("|"))).map_err(|e| e.to_string())?;
            kinds.push((re, leak(k["kind"].as_str().unwrap_or_default()), k["priority"].as_u64()));
        }
        let mut colloquial = Vec::new();
        for n in p["colloquial_notes"].as_array().into_iter().flatten() {
            let pat = n["pattern"].as_str().unwrap_or_default();
            if pat.is_empty() { continue; }
            let re = Regex::new(&regex::escape(&normalize_arabic_letters(pat))).map_err(|e| e.to_string())?;
            colloquial.push((re, n["note"].as_str().unwrap_or(pat).to_string()));
        }
        Ok(Lexicon {
            types,
            stages,
            composites,
            kinds,
            per_meter_millions: Regex::new(r"(\d+(?:\.\d+)?)?\s*(?:مليون|ملاين|ملايين)\s*(?:لل?مترا?)").unwrap(),
            price_before: Regex::new(r"(?:مليار\S*\s*(?:و\s*)?)?\d+(?:\.\d+)?\s*(?:مليون|ملاين|ملايين|مليار|ملايير|ملاير|للمترا?|لمتر|دج)?\s*$").unwrap(),
            phone: Regex::new(r"(?:\+?213|00213|0)[\s.-]*[5679](?:[\s.-]*\d){8}").unwrap(),
            // A monthly or yearly rent is not a sale price in any of the four languages the
            // rules read: the scale word is Latin as often as Arabic ("40 millions par mois"),
            // which the Arabic-only scale list let through.
            // The period group is case-insensitive: agencies write "Par Mois" and
            // "L'année" as often as the lower-case form. Arabic has no case, so the
            // flag changes nothing there.
            per_month: Regex::new(r"\d+(?:\.\d+)?\s*(?:مليون|ملاين|ملايين|مليار|ملاير|الف|ألف|دج|millions?|milliards?|mds?|milles?|k)?\s*(?i:(?:للشهر|في\s*الشهر|شهريا|للسن[ةه]|في\s*السن[ةه]|سنوياً?|par\s*mois|/\s*mois|le\s*mois|mensuel(?:le)?|par\s*an|/\s*an|l['’]ann[ée]e|chaque\s*mois|tous\s*les\s*mois|chaque\s*ann[ée]e|par\s*semaine|per\s*month|per\s*year|per\s*week|monthly|yearly|a\s*month|each\s*month))").unwrap(),
            per_hectare: Regex::new(r"(\d+(?:\.\d+)?)?\s*(?:مليون|ملاين|ملايين)\s*(?:لل?هكتار|في\s*الهكتار)").unwrap(),
            colloquial,
        })
    }

    fn by_id(&self, id: &str) -> Option<&Type> {
        self.types.iter().find(|t| t.id == id)
    }

    /// The property type as the record names it; None when it names none.
    pub fn property_type(&self, text: &str) -> Option<&'static str> {
        let norm = normalize_arabic_letters(&text.to_lowercase());
        // every strong hit, without hits inside a longer hit of another type ("فيني" in "سومي فيني")
        let mut hits: Vec<(usize, usize, usize)> = Vec::new(); // (start, end, type index)
        for (i, t) in self.types.iter().enumerate() {
            if let Some(re) = &t.strong {
                hits.extend(spans(re, &norm).into_iter().map(|(s, e)| (s, e, i)));
            }
        }
        let hits: Vec<(usize, usize, usize)> = hits.iter().copied()
            .filter(|&(s, e, i)| !hits.iter().any(|&(s2, e2, i2)| i2 != i && s2 <= s && e <= e2 && (e2 - s2) > (e - s)))
            .collect();
        let weak: Vec<usize> = self.types.iter().enumerate()
            .filter(|(_, t)| t.weak.as_ref().is_some_and(|re| !spans(re, &norm).is_empty()))
            .map(|(i, _)| i)
            .collect();
        let Some(&(_, _, first)) = hits.iter().min_by_key(|h| h.0) else {
            // "دار + فصاد": the plot word names a part of the house, so the house word is
            // the property type; a land word alone still reads as land.
            let house = weak.iter().copied().find(|&i| self.types[i].group == "house");
            return house.or_else(|| weak.first().copied()).map(|i| self.types[i].label);
        };
        let present = |id: &str| hits.iter().any(|h| self.types[h.2].id == id) || weak.iter().any(|&i| self.types[i].id == id);
        let first_t = &self.types[first];
        // construction stages: the most advanced one named wins over a house word or an earlier stage
        let stage_rank = |id: &str| self.stages.iter().position(|s| s == id);
        let is_stage = |id: &str| stage_rank(id).is_some() && id != "house";
        if first_t.group == "house" || is_stage(&first_t.id) {
            if let Some(best) = hits.iter().filter(|h| is_stage(&self.types[h.2].id)).max_by_key(|h| stage_rank(&self.types[h.2].id)) {
                return Some(self.types[best.2].label);
            }
        }
        // two units sold together
        for (label, parts) in &self.composites {
            if parts.iter().any(|p| *p == first_t.id) && parts.iter().all(|p| present(p)) {
                return Some(label);
            }
        }
        Some(first_t.label)
    }

    /// Text without per-unit prices ("2 مليون للمتر", "150 مليون للهكتار"), so a total is not
    /// read from them.
    pub fn strip_per_unit(&self, s: &str) -> String {
        let s = self.per_hectare.replace_all(s, " ");
        // a monthly rent ("2ملاين للشهر") is not a sale price
        let s = self.per_month.replace_all(&s, " ");
        self.per_meter_millions.replace_all(&s, " ").into_owned()
    }

    /// Per-m² prices in forms the price reader does not read: "2 ملاين للمترا" (20,000 DA),
    /// "مليون للمترا" (10,000 DA), "150 مليون للهكتار" (150 DA per m²).
    pub fn per_meter_text(&self, s: &str) -> Option<f64> {
        let n = |c: &regex::Captures| c.get(1).map_or(Some(1.0), |m| m.as_str().parse::<f64>().ok());
        if let Some(c) = self.per_meter_millions.captures(s) {
            return n(&c).map(|v| v * 10_000.0);
        }
        let c = self.per_hectare.captures(s)?;
        n(&c) // millions of centimes per hectare = DA per m²
    }

    /// One reading by the shared price reader ([`crate::price`]): (total in millions, DA per m²,
    /// plausible). `class` is "ارض" for land, "منزل" for built, None when unknown.
    fn read(&self, seg: &str, class: Option<&str>) -> (Option<f64>, Option<f64>, Option<bool>) {
        let special = self.per_meter_text(seg);
        // the price reader reads a bare number only after a price word
        let p = crate::price::parse(&format!("السعر {}", self.strip_per_unit(seg).trim()), class);
        let total = p.as_ref().and_then(|p| p.price_in_million);
        (total, special.or(p.as_ref().and_then(|p| p.price_per_meter_da)), p.and_then(|p| p.plausible))
    }

    /// The whole text, when no price word is followed by a price.
    pub fn read_text(&self, text: &str, class: Option<&str>) -> (Option<f64>, Option<f64>, Option<bool>) {
        let clean = self.phone.replace_all(text, " ");
        let special = self.per_meter_text(&clean);
        let p = crate::price::parse(&self.strip_per_unit(&clean), class);
        (p.as_ref().and_then(|p| p.price_in_million), special.or(p.as_ref().and_then(|p| p.price_per_meter_da)), p.and_then(|p| p.plausible))
    }

    /// Prices introduced by a price word ("اخر كلام", "طالب", "السعر", "عطاو", ...), each read by
    /// the shared price reader. `text` is normalised line by line. None when no price word is
    /// followed (or directly preceded) by a price.
    /// The colloquial price note the text uses ("على باب الله", "قابل للتفاوض"), if any.
    /// Algeria-only: the phrases come from this lexicon's `colloquial_notes`.
    pub fn colloquial_note(&self, text: &str) -> Option<String> {
        let t = normalize_arabic_letters(text);
        self.colloquial.iter().find(|(re, _)| re.is_match(&t)).map(|(_, n)| n.clone())
    }

    pub fn prices(&self, text: &str, class: Option<&str>) -> Option<Prices> {
        // Phone numbers are not prices; "|" and "/" separate fields like a new line.
        let clean = self.phone.replace_all(text, " ");
        let clean = clean.replace(['|', '/'], "\n");
        let text = clean.as_str();
        let mut marks: Vec<(usize, usize, &'static str, Option<u64>)> = Vec::new();
        for (re, kind, prio) in &self.kinds {
            for m in re.find_iter(text) {
                marks.push((m.start(), m.end(), kind, *prio));
            }
        }
        if marks.is_empty() {
            return None;
        }
        marks.sort_by_key(|m| m.0);
        // (priority, kind, total, per m², plausible)
        let mut found: Vec<(Option<u64>, &'static str, Option<f64>, Option<f64>, Option<bool>)> = Vec::new();
        let has_digit = |s: &str| s.chars().any(|c| c.is_ascii_digit());
        for (i, &(start, end, kind, prio)) in marks.iter().enumerate() {
            let stop = marks.get(i + 1).map_or(text.len(), |m| m.0);
            let after = &text[end..stop.max(end)];
            let line_end = after.find('\n').unwrap_or(after.len());
            let seg = if has_digit(&after[..line_end]) {
                &after[..line_end] // the price follows its word on the same line
            } else {
                // "طالب 580 مليون اخر كلام": the price is right before the word, on its line
                // Not when another price word comes earlier on the line: in "عطاو 80 طالب"
                // the 80 belongs to عطاو.
                let line_start = text[..start].rfind('\n').map_or(0, |p| p + 1);
                let prev_on_line = i > 0 && marks[i - 1].1 > line_start;
                match (!prev_on_line).then(|| self.price_before.find(&text[line_start..start])).flatten() {
                    Some(m) => &text[line_start + m.start()..start],
                    None => after,
                }
            };
            let (tot, ppm, plausible) = self.read(seg, class);
            if tot.is_some() || ppm.is_some() {
                found.push((prio, kind, tot, ppm, plausible));
            }
        }
        // The best price word decides; prices under other words are notes.
        let best = found.iter().filter_map(|f| f.0).min();
        let ranked = |want_total: bool| {
            found.iter().find(|f| best.is_some() && f.0 == best && if want_total { f.2.is_some() } else { f.3.is_some() })
        };
        let (t, p) = (ranked(true), ranked(false));
        if t.is_none() && p.is_none() {
            return None;
        }
        let mut out = Prices {
            total: t.and_then(|f| f.2),
            per_meter: p.and_then(|f| f.3),
            kind: t.or(p).map(|f| f.1),
            plausible: t.or(p).and_then(|f| f.4),
            notes: Vec::new(),
        };
        for f in &found {
            let chosen = t.is_some_and(|x| std::ptr::eq(x, f)) || p.is_some_and(|x| std::ptr::eq(x, f));
            if !chosen {
                if let Some(v) = f.2 {
                    out.notes.push((f.1, v, "total"));
                }
                if let Some(v) = f.3 {
                    out.notes.push((f.1, v, "per_meter"));
                }
            }
        }
        Some(out)
    }

    /// The group of a type label ("land", "house", ...), for callers that compare readers.
    pub fn group(&self, label: &str) -> Option<&str> {
        self.types.iter().find(|t| t.label == label).map(|t| t.group.as_str())
            .or_else(|| self.composites.iter().find(|c| c.0 == label).and_then(|c| c.1.first()).and_then(|id| self.by_id(id)).map(|t| t.group.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lx() -> Lexicon {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lexicon/real-estate/");
        Lexicon::from_json(&std::fs::read_to_string(format!("{root}property-types.json")).unwrap(),
                           &std::fs::read_to_string(format!("{root}prices.json")).unwrap()).unwrap()
    }

    #[test]
    fn types_as_written() {
        let l = lx();
        assert_eq!(l.property_type("ارض ناحية التوزوز 150م"), Some("أرض"));
        assert_eq!(l.property_type("جنان + محوط 4 حيوط به بسين"), Some("جنان"));
        assert_eq!(l.property_type("منزل 107م سومي فيني حي عطروش"), Some("سومي فيني"));
        assert_eq!(l.property_type("كركاس سومي فيني افونسي / ناحية الشواهين"), Some("سومي فيني افونسي"));
        assert_eq!(l.property_type("ناحية هرهاري اوجرينت\nمنزل كركاس"), Some("كركاس"));
        assert_eq!(l.property_type("بلاطفورم + لي بوطو / 3 افاصاد"), Some("بلاطفورم"));
        assert_eq!(l.property_type("قراج وابارتمون فيني / 3 غرف"), Some("كراج + شقة"));
        assert_eq!(l.property_type("كارني / اكاف+قراج+وسط الاول والثاني+ تيراس / فيني"), Some("منزل + كراج"));
        assert_eq!(l.property_type("2 غرف / وسط الدار / 2حواش"), Some("منزل"));
        assert_eq!(l.property_type("ارض فيها منزل 240م"), Some("أرض"));
        assert_eq!(l.property_type("طابق ارضي + 3 غرف + منزل"), Some("منزل"));
        assert_eq!(l.property_type("للبيع"), None);
    }

    #[test]
    fn colloquial_price_notes_are_algerian_data() {
        let l = lx();
        assert_eq!(l.colloquial_note("منزل 90م على باب الله").as_deref(), Some("على باب الله (sur offre)"));
        assert_eq!(l.colloquial_note("ارض السومة من عند الشاري").as_deref(), Some("السومة من عند الشاري"));
        assert_eq!(l.colloquial_note("شقة 80م قابل للتفاوض").as_deref(), Some("قابل للتفاوض"));
        assert_eq!(l.colloquial_note("شقة 80م"), None);
    }

    #[test]
    fn price_priority_and_shorthand() {
        let l = lx();
        // line by line, as the engine does (the normaliser alone joins lines)
        let n = |s: &str| s.split('\n').map(normalize_arabic_letters).collect::<Vec<_>>().join("\n");
        let land = Some("ارض");
        let built = Some("منزل");
        let p = l.prices(&n("السع طالب 380 مليون\nاخركلام 340 مليون"), land).unwrap();
        assert_eq!((p.total, p.kind), (Some(340.0), Some("final")));
        let p = l.prices(&n("طالب 45000 للمتر / عطاو 38000 للمتر"), land).unwrap();
        assert_eq!((p.per_meter, p.kind), (Some(45000.0), Some("asking")));
        let p = l.prices(&n("كارني\nطالب 4 للمتر"), land).unwrap();
        assert_eq!(p.per_meter, Some(40000.0), "one digit per m² = millions (owner 2026-11-23)");
        let p = l.prices(&n("سعر عطاولو 450 طالب 33 للمتر"), land).unwrap();
        assert_eq!((p.per_meter, p.total), (Some(33000.0), None));
        let p = l.prices(&n("بوتيكي\nطالب 1.3"), built).unwrap();
        assert_eq!(p.total, Some(1300.0));
        // the price word after the price; in "طالب 580 مليون اخر كلام" the 580 is طالب's
        // (the same price either way)
        let p = l.prices(&n("منزل 65 م\nطالب 580 مليون اخر كلام\nمتوفر صور"), built).unwrap();
        assert_eq!(p.total, Some(580.0));
        let p = l.prices(&n("منزل 65 م\n580 مليون اخر كلام"), built).unwrap();
        assert_eq!((p.total, p.kind), (Some(580.0), Some("final")));
        let p = l.prices(&n("سعر 3800 مليار\n3500 اخر كلام"), built).unwrap();
        assert_eq!(p.total, Some(3500.0));
        // unitless table confirmed 2026-11-19: house 2 digits = tenths of a milliard,
        // land 2 digits = thousands of DA per m²
        assert_eq!(l.prices(&n("منزل 220م\nطالب 12"), built).unwrap().total, Some(1200.0));
        assert_eq!(l.prices(&n("ارض 800م\nطالب 27"), land).unwrap().per_meter, Some(27000.0));
        // a number after another price word is not this word's price
        let p = l.prices(&n("عطاو 80 طالب فينتي كريدي\nالسعر: 130 مليون"), built).unwrap();
        assert_eq!((p.total, p.kind), (Some(130.0), Some("stated")));
        assert_eq!(crate::price::parse("شقة 100 متر F4 800 مليون", None).unwrap().price_in_million, Some(800.0));
        // a phone number is not a price
        assert_eq!(l.prices(&n("طالب 0661234567"), built), None);
        // per hectare, and "مليون للمترا" without a number
        assert_eq!(l.per_meter_text("150 مليون للهكتار"), Some(150.0));
        assert_eq!(l.per_meter_text("طالب مليون للمترا"), Some(10000.0));
        assert_eq!(l.per_meter_text("السعر 2 ملاين للمترا"), Some(20000.0));
        assert!(!l.strip_per_unit("سعر 2 مليون للمتر بتفاوض").contains('2'));
        assert_eq!(l.read_text("كراج للكراء
2ملاين للشهر قابل للتفاوض", Some("منزل")).0, None, "a monthly rent is not a sale price");
        // The same rule in French and English: the scale word is Latin, the period is not.
        assert_eq!(l.read_text("Hangar 600 m² à louer, 40 millions par mois", Some("مستودع")).0, None,
                   "a French monthly rent is not a sale price");
        assert_eq!(l.read_text("Appartement F3 à louer 45 mille par mois", Some("شقة")).0, None,
                   "a French rent in thousands is not a sale price");
        assert_eq!(l.read_text("Studio for rent, 25 million per month", None).0, None,
                   "an English monthly rent is not a sale price");
        // A sale price in the same shapes is still read.
        assert_eq!(l.read_text("Terrain 200m² prix 15 M DA", Some("أرض")).0, Some(1500.0));
        assert_eq!(l.read_text("بلاط فورم
170 ملبيون", None).0, Some(170.0));
    }

    /// 2.13.0: the spellings 2.12.0 missed. Each line fails if its alternative is
    /// removed from `per_month`, which is the behaviour this test exists to pin.
    #[test]
    fn rent_periods_in_every_spelling_are_not_sale_prices() {
        let l = lx();
        let n = |s: &str| s.split('\n').map(normalize_arabic_letters).collect::<Vec<_>>().join("\n");
        let cases: [(&str, &str); 9] = [
            ("chaque mois", "Loyer 40 millions chaque mois"),
            ("tous les mois", "Loyer 40 millions tous les mois"),
            ("chaque année", "Loyer 40 millions chaque année"),
            ("للسنة", "كراء 40 مليون للسنة"),
            ("في السنة", "كراء 40 مليون في السنة"),
            ("سنوياً", "كراء 40 مليون سنوياً"),
            ("per week", "Rent 40 million per week"),
            ("a month", "Rent 40 million a month"),
            ("each month", "Rent 40 million each month"),
        ];
        for (label, text) in cases {
            assert_eq!(l.read_text(&n(text), None).0, None, "{label} is a rent, not a sale price");
        }
        // Without the shadda, which is how it is typed most of the time.
        assert_eq!(l.read_text(&n("كراء 40 مليون سنويا"), None).0, None, "سنويا without shadda");
        // Case-insensitive Latin periods.
        assert_eq!(l.read_text("Loyer 40 millions Par Mois", None).0, None, "Par Mois");
        assert_eq!(l.read_text("Loyer 40 millions L'année", None).0, None, "L'année");
        // A mixed listing keeps its sale price: the rent clause is removed, not the sale.
        assert_eq!(
            l.read_text(&n("Terrain 2 milliards à vendre, location 40 millions par mois"), Some("أرض")).0,
            Some(2000.0),
            "the rent clause must not take the sale price with it"
        );
    }
}
