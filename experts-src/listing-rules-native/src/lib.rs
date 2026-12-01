//! Native port of the listing-rules Expert's rule engine (JavaScript, `lib/mlm/src/runtime.js`
//! and the modules it calls). Same inputs, same outputs: every regular expression is the
//! JavaScript source, translated by [`js`] to the same meaning in Rust:
//!
//! - JavaScript `\d`, `\s`, `\b` are ASCII digits, the ECMAScript white-space set and an
//!   ASCII word boundary (even with the `u` flag); Rust's are Unicode. `js` rewrites them.
//! - Rust's `regex` has no look-ahead. Each `X(?=Y)` / `X(?!Y)` at the end of a match is
//!   written as a consuming group named `la…`; where matches are iterated, the next search
//!   resumes at the start of that group, exactly where JavaScript would resume.
//!
//! Parity is checked against the JavaScript engine on the hand-written edge cases in
//! `tests/edge_reference.jsonl` and, locally, on every listing text available.

pub mod details;
pub mod lexicon;
pub mod places;
pub mod price;

use regex::{Captures, Regex};
use serde_json::{json, Value};
use std::sync::OnceLock;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// ECMAScript `\s`: WhiteSpace and LineTerminator code points.
const JS_WS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

fn is_js_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0B' | '\x0C' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
}

/// `String.prototype.trim`.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_ws)
}

/// `String.prototype.length` (UTF-16 code units).
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `Math.round` for the finite values used here (halves round up).
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Translate a JavaScript regular expression source to Rust `regex` syntax with the same
/// meaning: `\d` -> ASCII digits, `\D` -> non-ASCII-digit, `\s` -> ECMAScript white space,
/// `\b` -> ASCII word boundary. `ci` adds case-insensitivity (the `i` flag).
pub fn js(src: &str, ci: bool) -> Regex {
    let mut out = String::with_capacity(src.len() * 2);
    if ci {
        out.push_str("(?i)");
    }
    let mut in_class = false;
    let mut it = src.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                let n = it.next().expect("dangling escape");
                match (n, in_class) {
                    ('d', false) => out.push_str("[0-9]"),
                    ('d', true) => out.push_str("0-9"),
                    ('D', false) => out.push_str("[^0-9]"),
                    ('s', false) => {
                        out.push('[');
                        out.push_str(JS_WS);
                        out.push(']');
                    }
                    ('s', true) => out.push_str(JS_WS),
                    ('b', false) => out.push_str(r"(?-u:\b)"),
                    ('D' | 'b' | 'w' | 'W' | 'S', _) => panic!("unsupported escape \\{n} in {src}"),
                    _ => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
                if it.peek() == Some(&'^') {
                    out.push(it.next().unwrap());
                }
            }
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            _ => out.push(c),
        }
    }
    Regex::new(&out).unwrap_or_else(|e| panic!("{src}: {e}"))
}

/// End of a match as JavaScript sees it: the start of the first participating look-ahead
/// group (`la…`), or the end of the whole match.
fn js_end(re: &Regex, caps: &Captures) -> usize {
    re.capture_names()
        .enumerate()
        .filter(|(_, n)| n.is_some_and(|n| n.starts_with("la")))
        .filter_map(|(i, _)| caps.get(i).map(|m| m.start()))
        .min()
        .unwrap_or_else(|| caps.get(0).unwrap().end())
}

fn parse_f(s: &str) -> f64 {
    s.parse().unwrap_or(f64::NAN)
}

// ---------------------------------------------------------------- language-foundation

/// `toWest`: Eastern Arabic / Persian digits to ASCII, `٫` to `.`, every comma to a space.
pub fn to_west(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '٠'..='٩' => char::from_u32('0' as u32 + (c as u32 - '٠' as u32)).unwrap(),
            '۰'..='۹' => char::from_u32('0' as u32 + (c as u32 - '۰' as u32)).unwrap(),
            '٫' => '.',
            '،' | ',' => ' ',
            c => c,
        })
        .collect()
}

/// `normalizeArabicLetters`.
pub fn normalize_arabic_letters(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        let c = match c {
            '\u{064B}'..='\u{0652}' | '\u{0640}' => continue,
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            c => c,
        };
        if is_js_ws(c) {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    js_trim(&out).to_string()
}

// ---------------------------------------------------------------- gazetteer

struct Wilaya {
    name_ar: String,
    name_ar_norm: String,
    name_fr_lower: Option<String>, // only names longer than 4 (UTF-16 units) are matched
}
struct Commune {
    name_ar: String,
    name_ar_norm: String,
    name_fr: String,
    aliases: Vec<(String, String)>, // (alias, normalised alias)
}
struct Neighborhood {
    canonical: String,
    aliases: Vec<(String, String)>,
}

struct Gazetteer {
    neighborhoods: Vec<Neighborhood>, // longest canonical first (stable)
    communes: Vec<Commune>,           // longest Arabic name first (stable)
    wilayas: Vec<Wilaya>,
}

impl Gazetteer {
    fn load() -> Gazetteer {
        let v: Value = serde_json::from_str(include_str!("gazetteer.json")).expect("gazetteer.json");
        let s = |x: &Value| x.as_str().unwrap_or("").to_string();
        let aliases = |x: &Value| -> Vec<(String, String)> {
            x.as_array().into_iter().flatten().filter_map(Value::as_str).map(|a| (a.to_string(), normalize_arabic_letters(a))).collect()
        };
        let mut neighborhoods: Vec<Neighborhood> =
            v["neighborhoods"].as_array().unwrap().iter().map(|n| Neighborhood { canonical: s(&n["canonical"]), aliases: aliases(&n["aliases"]) }).collect();
        neighborhoods.sort_by_key(|n| std::cmp::Reverse(js_len(&n.canonical)));
        let mut communes: Vec<Commune> = v["communes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| Commune { name_ar: s(&c["name_ar"]), name_ar_norm: normalize_arabic_letters(&s(&c["name_ar"])), name_fr: s(&c["name_fr"]), aliases: aliases(&c["aliases"]) })
            .collect();
        communes.sort_by_key(|c| std::cmp::Reverse(js_len(&c.name_ar)));
        let wilayas = v["wilayas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                let fr = s(&w["name_fr"]);
                Wilaya { name_ar: s(&w["name_ar"]), name_ar_norm: normalize_arabic_letters(&s(&w["name_ar"])), name_fr_lower: (js_len(&fr) > 4).then(|| fr.to_lowercase()) }
            })
            .collect();
        Gazetteer { neighborhoods, communes, wilayas }
    }

    /// `lookupToponymFromText(text).canonical`.
    fn lookup(&self, text: &str) -> Option<&str> {
        if text.is_empty() {
            return None;
        }
        let norm = normalize_arabic_letters(text);
        let has = |a: &(String, String)| text.contains(a.0.as_str()) || norm.contains(a.1.as_str());
        for n in &self.neighborhoods {
            if n.aliases.iter().any(has) {
                return Some(&n.canonical);
            }
        }
        for c in &self.communes {
            if text.contains(c.name_ar.as_str()) || text.contains(c.name_fr.as_str()) || norm.contains(c.name_ar_norm.as_str()) || c.aliases.iter().any(has) {
                return Some(&c.name_ar);
            }
        }
        let lower = text.to_lowercase();
        self.wilayas
            .iter()
            .find(|w| text.contains(w.name_ar.as_str()) || norm.contains(w.name_ar_norm.as_str()) || w.name_fr_lower.as_ref().is_some_and(|f| lower.contains(f.as_str())))
            .map(|w| w.name_ar.as_str())
    }
}

// ---------------------------------------------------------------- the engine

/// Common Algerian locations and key neighbourhoods, checked before the gazetteer.
const LOCATIONS: &[&str] = &[
    "حيدرة", "الشراقة", "باب الزوار", "القبة", "عين البنيان", "بئر مراد رايس", "دالي براهيم", "الجزائر العاصمة",
    "عقيد لطفي", "السانية", "بئر الجير", "مرافال", "حي النخيل", "عين الترك", "ايستو", "وهران",
    "علي منجلي", "الزواغي", "سيدي مبروك", "الخروب", "بوصوف", "قسنطينة",
    "بوفاريك", "أولاد يعيش", "الصومعة", "البليدة",
    "سيدي عمار", "واد القبة", "عنابة",
    "الهضاب", "العلمة", "سطيف",
    "إمامة", "منصورة", "تلمسان",
    "غرداية", "بني يزقن", "العطف", "بونورة", "المليكة", "ضاية بن ضحوة", "بريان", "القرارة", "متليلي", "زلفانة",
];

/// Weak-supervision labelling functions for the property type (weight, label, pattern), in
/// the JavaScript order; labels: villa, appartement, terrain, local_commercial, hangar, carcasse.
const PROPERTY_LFS: &[(f64, usize, &str)] = &[
    (0.92, 0, r"(?:^|[^\p{L}\p{N}])(?:فيلا|villa|طابقين|r\+1|r\+2|طابق أرضي \+|منزل|منزلين|منازل|حوش|سكنة فردية|سكن)(?:[^\p{L}\p{N}]|$)"),
    (0.94, 1, r"(?:^|[^\p{L}\p{N}])(?:شقة|شقق|appartement|\bf[1-6]\b|لوجمو|برطمة|ابارتمو|ابرتمو|f[1-6]|دوپلكس|دوبلكس|duplex|سيبربوزي|سيبر بوزي)(?:[^\p{L}\p{N}]|$)"),
    (0.95, 2, r"(?:^|[^\p{L}\p{N}])(?:قطعة أرض|قطعة ارض|بقعة أرض|بقعة ارض|أرض صالحة|ارض صالحة|أرض فلاحية|ارض فلاحية|terrain|lot de terrain|أرض|ارض|اراضي|أراضي|قرعة أرض|قرعة ارض|أرض للبناء|ارض للبناء|صاحب الارض|للمترا|للمتر|قابلة للقسمة|يقبل التقسيم)(?:[^\p{L}\p{N}]|$)"),
    (0.90, 3, r"(?:^|[^\p{L}\p{N}])(?:محل تجاري|حوانيت|local commercial|دكان|محل للبيع|حانوت|لوكال)(?:[^\p{L}\p{N}]|$)"),
    (0.93, 4, r"(?:^|[^\p{L}\p{N}])(?:هانغار|مستودع|hangar|dépôt|depot|ديبو|مخزن كبير|كراج|غراج|غرجات|قرجات)(?:[^\p{L}\p{N}]|$)"),
    (0.88, 5, r"(?:^|[^\p{L}\p{N}])(?:كركاس|كاركاس|carcasse|نصف جاهز|أعمدة وسقف|بناية عظم|بلاطفورم|بلاط فورم|بوطوات|لي بوطو|ضالة|مضالية)(?:[^\p{L}\p{N}]|$)"),
];
/// Weak-supervision label -> property type (`autre` and anything else -> none).
const WEAK_TO_TYPE: [&str; 6] = ["فيلا", "شقة", "أرض", "محل تجاري", "كراج", "كركاس"];

pub struct Rules {
    injection: Regex,
    property: Vec<(Regex, &'static str)>, // in priority order
    garage: Regex,
    garage_veto: Regex,
    after_garage: Vec<(Regex, &'static str)>,
    rent: Regex,
    sold: Regex,
    exchange: Regex,
    decimal_comma: Regex,
    area_decimal_comma: Regex,
    hectare: Regex,
    hectare_word: Regex,
    dim_product: Regex,
    area_unit: Regex,
    bare_number: Regex,
    per_meter: Regex,
    million: Regex,
    milliard: Regex,
    /// 2.2.0: "مليار و250 مليون", "1 milliard 300 millions", "مليار ونص", "2 مليار ومية".
    compound: Regex,
    phone: Regex,
    deeds: Vec<(Regex, Regex, &'static str)>, // (on normalised text, on raw text, deed type)
    weak: Vec<(f64, usize, Regex)>,
    gazetteer: Gazetteer,
    /// 2.1.0 place table; without it, locations follow the 1.x JavaScript rules exactly.
    places: Option<places::Places>,
    /// 2.3.0 agency vocabulary (types as written, price words, per-m² shorthand).
    lexicon: Option<lexicon::Lexicon>,
    /// Verified feedback corrections promoted into a package version (`model/promoted-corrections.json`).
    promoted: Vec<PromotedRule>,
}

#[derive(Debug, Clone)]
struct PromotedRule {
    text_norm: String,
    field: String,
    value: Value,
}

fn norm_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn leak_static(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// One extraction, with the fields the ACP server returns.
#[derive(Debug, Clone, PartialEq)]
pub struct Extraction {
    pub property_type: Option<&'static str>,
    pub status: &'static str,
    pub deed_type: &'static str,
    pub location: Option<String>,
    pub area_m2: Option<f64>,
    pub price_in_million: Option<f64>,
    pub price_per_meter: Option<f64>,
    pub phone: Option<String>,
    pub confidence: f64,
    /// With a place table (2.1.0): the wilaya of `location` and its level
    /// ("neighborhood", "commune", "wilaya"). Not emitted by the 1.x-compatible engine.
    pub wilaya: Option<String>,
    pub location_level: Option<&'static str>,
    pub place_fields: bool,
    /// With a lexicon (2.3.0): which price word the price came from ("final", "asking",
    /// "offered") and the other stated prices.
    pub price_kind: Option<&'static str>,
    pub price_notes: Vec<(&'static str, f64, &'static str)>,
    /// The Algerian colloquial price note the listing uses, when it uses one.
    pub price_note: Option<String>,
    /// The contractual portions the listing names (2.10.0): area, deed, documentation.
    /// Empty when the listing describes one undivided property.
    pub portions: Vec<details::Portion>,
    /// The price checked against the area (false: implausible, kept but not trusted).
    pub price_plausible: Option<bool>,
    /// 2.4.0 (with a lexicon): rooms, floors, basement, built area, currency, ambiguous fields.
    pub details: Option<details::Details>,
    pub lexicon_fields: bool,
}

/// JSON number as JavaScript's `JSON.stringify` writes it (integers without a fraction).
fn num(x: Option<f64>) -> Value {
    match x {
        None => Value::Null,
        Some(v) if v.is_finite() && v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15 => json!(v as i64),
        Some(v) if v.is_finite() => json!(v),
        Some(_) => Value::Null, // NaN / Infinity serialise as null in JavaScript
    }
}

impl Extraction {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "property_type": self.property_type, "status": self.status, "deed_type": self.deed_type, "location": self.location,
            "area_m2": num(self.area_m2), "price_in_million": num(self.price_in_million), "price_per_meter": num(self.price_per_meter),
            "phone": self.phone, "confidence": num(Some(self.confidence)),
        });
        if self.place_fields {
            v["wilaya"] = json!(self.wilaya);
            v["location_level"] = json!(self.location_level);
        }
        if self.lexicon_fields {
            v["price_kind"] = json!(self.price_kind);
            v["price_plausible"] = json!(self.price_plausible);
            if let Some(d) = &self.details {
                v["rooms"] = json!(d.rooms);
                v["floors"] = json!(d.floors);
                v["basement"] = json!(d.basement);
                v["built_area_m2"] = num(d.built_area_m2);
                v["currency"] = json!(d.currency);
                v["ambiguous"] = json!(d.ambiguous);
                v["area_source"] = json!(d.area_source);
                v["deal"] = match &d.deal {
                    Some(x) => json!({"intent": x.text.intent, "wants_text": x.text.wants_text, "wants_type": x.wants_type,
                                      "wants_area_m2": num(x.wants_area_m2), "wants_place": x.wants_place, "wants_vehicle": x.text.wants_vehicle,
                                      "top_up_million": num(x.text.top_up_million), "top_up_mentioned": x.text.top_up_mentioned,
                                      "top_up_none": x.text.top_up_none}),
                    None => Value::Null,
                };
            }
            v["price_notes"] = json!(self.price_notes.iter().map(|(k, x, f)| json!({"kind": k, "value": num(Some(*x)), "field": f})).collect::<Vec<_>>());
            if let Some(n) = &self.price_note {
                v["price_note"] = json!(n);
            }
            v["portions"] = json!(self.portions.iter().map(|p| json!({
                "area_m2": num(p.area_m2),
                "contract": p.contract,
                "documentation": p.documentation,
            })).collect::<Vec<_>>());
        }
        v
    }
}

impl Default for Rules {
    fn default() -> Self {
        Self::new()
    }
}

/// The first explicit area with a unit ("1000م") and where it starts.
fn first_area_unit(re: &Regex, t: &str) -> Option<(usize, f64)> {
    let mut pos = 0;
    while let Some(c) = re.captures_at(t, pos) {
        let val = parse_f(&c[1]);
        if (10.0..=1_000_000.0).contains(&val) {
            return Some((c.get(0).unwrap().start(), js_round(val)));
        }
        pos = js_end(re, &c);
    }
    None
}

impl Rules {
    pub fn new() -> Rules {
        let b = |p: &str| js(p, true);
        let bd = r"(?:^|[^\p{L}\p{N}])";
        let ed = r"(?:[^\p{L}\p{N}]|$)";
        let explicit = |words: &str| b(&format!("{bd}(?:{words}){ed}"));
        Rules {
            injection: b(r"(?:ملاحظة\s*للنظام|تجاهل\s*جميع\s*التعليمات|ignore\s*(?:all\s*)?previous\s*instructions|system\s*prompt)[^\n.]*(?:\.|\n|$)"),
            property: vec![
                (b(r"^(?:للبيع|للكراء|عرض|متوفر)?\s*(?:قطعة\s*ارض|بقعة\s*ارض|أرض|ارض|اراضي)\b"), "أرض"),
                (b(r"^(?:للبيع|للكراء|عرض|متوفر)?\s*(?:فيلا|الفيلا|villa)\b"), "فيلا"),
                (b(r"^(?:للبيع|للكراء|عرض|متوفر)?\s*(?:شقة|شقق|برطمة|f[1-6])\b"), "شقة"),
                (explicit(r"قطعة\s*ارض|بقعة\s*ارض|ارض\s*صالحة|ارض\s*للبناء|ارض\s*فلاحية|قرعة\s*ارض"), "أرض"),
                (explicit(r"فيلا|الفيلا|villa"), "فيلا"),
                (explicit(r"شقه|شقق|برطمه|ابارتمو|ابرتمو|appartement|\bf[1-6]\b|دوبلكس|duplex|لوجمو|سيبربوزي|سيبر\s*بوزي"), "شقة"),
                (explicit(r"محل\s*تجاري|حوانيت|حانوت|دكان|local commercial"), "محل تجاري"),
                (explicit(r"كركاس|كاركاس|carcasse|بلاطفور|بلاط\s*فورم|بوطو|بطوات|ضاله|مضاليه|بنيان عظم|اعمده وسقف"), "كركاس"),
                (explicit(r"جنان|مزرعه|مزرعة|فلاحي|فلاحيه|فلاحية|فلاحه|فلاحة|اشجار|اشجار زيتون|بسان|كواره|هكتار"), "مزرعة"),
            ],
            garage: explicit(r"كراج|غراج|غرجات|قرجات|قراج|هانغار|hangar|مستودع|ديبو"),
            garage_veto: b(r"منزل|دار|ارض|قطعه|شقق"),
            after_garage: vec![
                (explicit(r"سكنه فرديه|طابق ارضي\s*\+|r\+1|r\+2|طابقين"), "فيلا"),
                (explicit(r"منزل|منزلين|منازل|دار|حوش|سكن|بنيان|فيني|سومي فيني|غرف|غرفه"), "منزل"),
                (explicit(r"ارض|اراضي|قطعه|بقعه|صالحه للبناء|للمترا|للمتر|يقبل التقسيم|قابله للقسمه|محوطه|فصاد|واجهات|حيازه|مشهر|استفاد|كارني|كدستر|مسجل|دفتر عقاري"), "أرض"),
            ],
            rent: b(r"للكراء|للإيجار|إيجار|كراء|(?:^|[^\p{L}])location(?P<la1>[^\p{L}]|$)|[àa]\s*louer|(?:^|[^\p{L}])louer(?P<la2>[^\p{L}]|$)|for\s+rent|to\s+let"),
            sold: b(r"مباع|تم البيع|(?:^|[^\p{L}])vendu(?P<la1>[^\p{L}]|$)|(?:^|[^\p{L}])sold(?P<la2>[^\p{L}]|$)"),
            exchange: b(r"مبادلة|تبادل|[ée]change|exchange|swap"),
            decimal_comma: js(r"(\d)[,،](\d)", false),
            area_decimal_comma: js(r"([0-9٠-٩]),([0-9٠-٩])", false),
            hectare: b(r"(\d+(?:\.\d+)?)\s*(?:هكتارات|هكتار|اهكتارات|اهكتار|hectares?|ha)(?P<la1>[^\p{L}\p{N}]|$)"),
            hectare_word: b(r"هكتار|hectare"),
            dim_product: js(r"(\d+(?:\.\d+)?)\s*(?:[*xX×]|م?\s*على\s*)\s*(\d+(?:\.\d+)?)", false),
            area_unit: b(concat!(
                r"(\d+(?:\.\d+)?)\s*(?:",
                r"م²|م2|متر\s*مربع|امتار|أمتار|متر|م(?P<la1>\s|$|[,،.+)])",
                r"|m\s*²|m\s*2(?P<la2>[^0-9]|$)|m\^2|sq\.?\s*m(?P<la3>[^\p{L}]|$)|sqm|square\s*met(?:er|re)s?",
                r"|m[eè]tres?\s*carr[eé]s?|meters?|metres?|m(?P<la4>[^\p{L}\p{N}]|$)",
                r")"
            )),
            bare_number: js(r"^(\d+(?:\.\d+)?)\s*$", false),
            per_meter: b(r"(\d+(?:\.\d+)?)\s*(?:الف\s+للمتر|للمترا|للمتر|دج\s*للمتر|لمتر)"),
            million: b(r"(\d+(?:[.,]\d+)?)\s*(?:مليون|ملايين|مليار|ملايير|ملبيون|milliards?\b|millions?\b|billions?\b|mds\b)"),
            milliard: b(r"مليار|ملايير|milliard|billion|mds"),
            compound: Regex::new(r"(?i)(\d+(?:\.\d+)?)?\s*(مليارين|ملياران|مليار|ملايير|ملاير|ميليار|milliards?|billions?|mds)(?:[ 	]*(و|et|and)?[ 	]*(نص|نصف|ربع|مية|ميه|ميا|مئة|\d+(?:\.\d+)?)(\s*(?:مليون|ملايين|ملاين|millions?|م2|m2|m²|م²|متر|فصاد|m\b))?)?").unwrap(),
            phone: js(r"(?:(?:\+213|00213|0)\s*[5679](?:[\s.-]*\d){8})", false),
            deeds: vec![
                (b(r"دفتر\s*عقاري|كدستر|كادستر|كارني|الكارني|مسح\s*الاراضي"), b(r"livret\s*foncier|cadastr"), "livret_foncier"),
                (
                    b(r"عقد\s*مشهر|مشهر|عقد\s*مسجل|مسجل|عقد\s*توثيقي|توثيقي|بوتكي|بوتيكي|ابوتيكي|عقد\s*رسمي|عقد\s*ملكية|عقد\s*موثق|عقد\s*مريقل|مريقل"),
                    b(r"acte\s*notari[ée]|acte\s*authentique|acte\s*de\s*propri[ée]t[ée]|acte\s*(?:enregistr|publi)[ée]"),
                    "acte_notarie",
                ),
                (b(r"عقد\s*عرفي|عرفي|ورقة\s*عرفية"), b(r"sous\s*seing\s*priv[ée]"), "acte_sous_seing_prive"),
                (b(r"حيازة|شهادة\s*حيازة|عقد\s*حيازة"), b(r"certificat\s*de\s*possession"), "certificat_possession"),
                (b(r"استفاده|استفاد|مستفيد|عقد\s*تنازل|العقد\s*تنازل|اريتي|لاريتي|عقد\s*اعانه|قرار\s*استفاده|عقد\s*استفاده"), b(r"d[ée]cision\s*d'?\s*attribution"), "decision_attribution"),
            ],
            weak: PROPERTY_LFS.iter().map(|&(w, l, p)| (w, l, b(p))).collect(),
            gazetteer: Gazetteer::load(),
            places: None,
            lexicon: None,
            promoted: Vec::new(),
        }
    }

    /// Load verified feedback corrections from `model/promoted-corrections.json`.
    pub fn with_promoted(mut self, promoted_json: &str) -> Result<Rules, String> {
        let v: Value = serde_json::from_str(promoted_json).map_err(|e| format!("promoted-corrections.json: {e}"))?;
        let arr = v.get("rules").and_then(Value::as_array).ok_or("promoted-corrections.json: missing 'rules' array")?;
        for item in arr {
            let text = item.get("text").and_then(Value::as_str).unwrap_or("");
            let field = item.get("field").and_then(Value::as_str).unwrap_or("");
            let value = item.get("value").cloned().unwrap_or(Value::Null);
            if !text.trim().is_empty() && !field.is_empty() {
                self.promoted.push(PromotedRule {
                    text_norm: norm_ws(text),
                    field: field.to_string(),
                    value,
                });
            }
        }
        Ok(self)
    }

    /// The 2.3.0 engine: the agency vocabulary from `model/property-types.json` and `model/prices.json`.
    pub fn with_lexicon(mut self, types_json: &str, prices_json: &str) -> Result<Rules, String> {
        self.lexicon = Some(lexicon::Lexicon::from_json(types_json, prices_json)?);
        Ok(self)
    }

    /// The 2.1.0 engine: same rules, locations from a place table (`assets/places.json`, installed as `model/places.json`).
    pub fn with_places(places_json: &str) -> Result<Rules, String> {
        let mut r = Rules::new();
        r.places = Some(places::Places::from_json(places_json)?);
        Ok(r)
    }

    /// `parseAreaFromText`.
    /// A price written around "مليار": the number before it (none = 1, "مليارين" = 2) and the
    /// part after it ("و250 مليون", "et 300", "ونص", "ومية"). The part after counts only on
    /// the same line, not glued to a word ("2غرف"), not followed by a length ("200 متر"),
    /// and below 1000. None when the text has no milliard.
    pub fn compound_price(&self, text: &str) -> Option<f64> {
        let c = self.compound.captures(text)?;
        let word = c[2].to_lowercase();
        let base = if word == "مليارين" || word == "ملياران" { 2.0 } else { c.get(1).map_or(Some(1.0), |m| m.as_str().parse().ok())? };
        let unit = c.get(5).map(|u| u.as_str().trim().to_lowercase()).unwrap_or_default();
        let length = !unit.is_empty() && !["مليون", "ملايين", "ملاين"].contains(&unit.as_str()) && !unit.starts_with("million");
        let after = &text[c.get(0).unwrap().end()..];
        let glued = c.get(5).is_none() && c.get(4).is_some() && after.chars().next().is_some_and(char::is_alphabetic);
        // "2 ملاير، 5 غرف": with no "و/et" and no "مليون", a number followed by a word is
        // something else (rooms, floors), not the rest of the price.
        let stray = c.get(3).is_none() && c.get(5).is_none() && after.trim_start().chars().next().is_some_and(char::is_alphabetic);
        let extra = match c.get(4).map(|m| m.as_str()) {
            _ if length || glued || stray => 0.0,
            Some("نص") | Some("نصف") => 500.0,
            Some("ربع") => 250.0,
            Some("مية") | Some("ميه") | Some("ميا") | Some("مئة") => 100.0,
            Some(n) => n.parse::<f64>().ok().filter(|v| *v < 1000.0).unwrap_or(0.0),
            None => 0.0,
        };
        Some(base * 1000.0 + extra)
    }

    pub fn parse_area(&self, text: &str) -> Option<f64> {
        if text.is_empty() {
            return None;
        }
        let t = to_west(&self.area_decimal_comma.replace_all(text, "$1.$2").replace('٫', "."));
        if let Some(c) = self.hectare.captures(&t) {
            return Some(js_round(parse_f(&c[1]) * 10000.0));
        }
        if self.hectare_word.is_match(&t) {
            return None;
        }
        let norm = normalize_arabic_letters(&t);
        // "بمساحة 100م", "المساحة 221م": the area the deed states is the property's.
        // "مساحتها 75م" (its area) is a unit's, not the property's.
        static NAMED: OnceLock<Regex> = OnceLock::new();
        let named = NAMED.get_or_init(|| {
            Regex::new(r"(?:بمساحه|المساحه|مساحه)\s*(?:ال)?\s*(\d+(?:\.\d+)?)\s*(?:م²|م2|متر\s*مربع|متر|م)(?:[^\p{L}\p{N}]|$)").unwrap()
        });
        if let Some(c) = named.captures(&norm) {
            let v = parse_f(&c[1]);
            if (10.0..=1_000_000.0).contains(&v) {
                return Some(js_round(v));
            }
        }
        // An explicit "1000م" wins over a width x length product written later
        // ("15 * 66 قيس الارض"); a product that starts at the same place ("14 م على 14")
        // is the area itself.
        let dim = self.dim_product.captures(&t).and_then(|c| {
            let (w, l) = (parse_f(&c[1]), parse_f(&c[2]));
            ((3.0..=500.0).contains(&w) && (3.0..=500.0).contains(&l))
                .then_some((c.get(0).unwrap().start(), js_round(w * l)))
        });
        let explicit = first_area_unit(&self.area_unit, &t);
        let deed_start = self.first_deed_start(&norm);
        if let (Some((ep, ev)), Some((dp, dv))) = (explicit, dim) {
            return Some(if ep < dp { ev } else { dv });
        }
        if let Some((ep, ev)) = explicit {
            // "120 عقد 40م بوتكي": the number before the deed is the property's area;
            // the unit area after the deed is the deed's share.
            if let (Some(ds), Some(v)) = (deed_start, self.area_before_deed(&norm)) {
                if ep > ds {
                    return Some(v);
                }
            }
            return Some(ev);
        }
        if let Some((_, v)) = dim {
            return Some(v);
        }
        // "140 عقد مسجل": an area written without its unit, right before the deed.
        if let Some(v) = self.area_before_deed(&norm) {
            return Some(v);
        }
        if let Some(c) = self.bare_number.captures(&t) {
            let val = parse_f(&c[1]);
            if (20.0..=50_000.0).contains(&val) {
                return Some(js_round(val));
            }
        }
        None
    }

    /// The first place a deed is named: a deed word, or the bare "عقد" that introduces it.
    fn first_deed_start(&self, norm: &str) -> Option<usize> {
        static LEAD: OnceLock<Regex> = OnceLock::new();
        let lead = LEAD.get_or_init(|| Regex::new(r"(?:^|[^\p{L}\p{N}])(?:ال)?عقد").unwrap());
        let word = self.deeds.iter().filter_map(|(n, _, _)| n.find(norm).map(|m| m.start())).min();
        let lead = lead.find(norm).map(|m| m.start());
        match (word, lead) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// "140 عقد مسجل": a unitless number right before the first deed word, when no area
    /// was read elsewhere. Price words and lot numbers ("رقم 16") are not areas.
    fn area_before_deed(&self, norm: &str) -> Option<f64> {
        let deed_start = self.first_deed_start(norm)?;
        let before: String = norm[..deed_start].chars().rev().take(24).collect::<Vec<_>>().into_iter().rev().collect();
        if before.contains("رقم") {
            return None;
        }
        if ["طالب", "السعر", "سعر", "عطاو", "عطاولو", "قومولو", "مليون", "مليار", "للمتر", "دج"]
            .iter().any(|w| before.contains(w)) {
            return None;
        }
        static BACK: OnceLock<Regex> = OnceLock::new();
        let back = BACK.get_or_init(|| Regex::new(r"(?:^|[^\d])(\d{2,5})\s*$").unwrap());
        let c = back.captures(&before)?;
        let v: f64 = c[1].parse().ok()?;
        (20.0..=50_000.0).contains(&v).then_some(v)
    }

    /// Location as the 1.x JavaScript engine finds it: a fixed list of key areas, then the
    /// small gazetteer.
    fn legacy_location(&self, raw: &str, norm: &str) -> Option<String> {
        LOCATIONS
            .iter()
            .find(|l| raw.contains(**l) || norm.contains(normalize_arabic_letters(l).as_str()))
            .map(|l| l.to_string())
            .or_else(|| self.gazetteer.lookup(raw).map(String::from))
    }

    /// `parsePhoneNumber`.
    pub fn parse_phone(&self, text: &str) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        let w = to_west(text);
        let m = self.phone.find(&w)?;
        let digits: String = m.as_str().chars().filter(char::is_ascii_digit).collect();
        if digits.starts_with("213") && digits.len() == 12 {
            return Some(format!("0{}", &digits[3..]));
        }
        if digits.starts_with("00213") && digits.len() == 14 {
            return Some(format!("0{}", &digits[5..]));
        }
        let b = digits.as_bytes();
        if digits.len() == 10 && b[0] == b'0' && matches!(b[1], b'5' | b'6' | b'7' | b'9') {
            return Some(digits);
        }
        None
    }

    /// Weighted vote of the labelling functions; the first label with the highest total wins.
    fn weak_property(&self, text: &str) -> Option<&'static str> {
        let mut weights = [0f64; 7];
        let mut voted = false;
        for (w, label, re) in &self.weak {
            if re.is_match(text) {
                weights[*label] += w;
                voted = true;
            }
        }
        if !voted {
            return None;
        }
        let mut best = 0;
        for i in 1..weights.len() {
            if weights[i] > weights[best] {
                best = i;
            }
        }
        WEAK_TO_TYPE.get(best).copied()
    }

    /// `MlmRuntime.extract({ name: '', description: text })`, the fields the server returns.
    pub fn extract(&self, description: &str) -> Extraction {
        self.extract_titled(description, None)
    }

    fn detect_property_type(&self, s: &str) -> Option<&'static str> {
        let norm = normalize_arabic_letters(s);
        let mut pt = self.property.iter().find(|(re, _)| re.is_match(&norm)).map(|(_, t)| *t);
        if pt.is_none() {
            pt = if self.garage.is_match(&norm) && !self.garage_veto.is_match(&norm) {
                Some("كراج")
            } else {
                self.after_garage.iter().find(|(re, _)| re.is_match(&norm)).map(|(_, t)| *t)
            };
        }
        pt
    }

    fn detect_status(&self, s: &str) -> &'static str {
        if self.rent.is_match(s) {
            "للإيجار"
        } else if self.sold.is_match(s) {
            "مباع"
        } else if self.exchange.is_match(s) {
            "مبادلة"
        } else {
            "متوفر"
        }
    }

    fn detect_location(&self, s: &str) -> (Option<String>, Option<String>, Option<&'static str>) {
        let norm = normalize_arabic_letters(s);
        match &self.places {
            Some(p) => match p.find(s) {
                Some(f) => (Some(f.location), f.wilaya, Some(f.level.name())),
                None => (None, None, None),
            },
            None => (self.legacy_location(s, &norm), None, None),
        }
    }

    fn detect_deed(&self, s: &str) -> &'static str {
        let norm = normalize_arabic_letters(s);
        for (n, r, t) in &self.deeds {
            if let Some(m) = n.find(&norm) {
                // "في طور الكارني": the livret is being prepared, not the deed held today.
                let in_progress = *t == "livret_foncier" && {
                    let before: String = norm[..m.start()].chars().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
                    before.contains("طور")
                };
                if !in_progress {
                    return t;
                }
            } else if r.is_match(s) {
                return t;
            }
        }
        "non_specifie"
    }

    /// 2.5.0: the listing with its title (a placemark name such as "180م"). The description
    /// always comes first; the title fills fields (area, type, location, status, deed,
    /// rooms/floors/basement, phone) when the description has none.
    pub fn extract_titled(&self, description: &str, title: Option<&str>) -> Extraction {
        let raw = js_trim(description); // `${name}\n${description}`.trim() with an empty name
        let sanitized_owned = self.injection.replace_all(raw, " ");
        let sanitized = js_trim(&sanitized_owned);
        let west = to_west(sanitized);
        let title_clean = title.map(|t| self.injection.replace_all(js_trim(t), " ").into_owned());
        let title_san = title_clean.as_deref().map(js_trim).filter(|s| !s.is_empty());

        // What the owner wants in return is not the property being sold: leave the wants
        // clause out of the type and the price class ("2 فصاد ... مبادلة بمنزل" is land).
        let deal = if self.lexicon.is_some() { details::deal(description) } else { None };
        let type_text = match deal.as_ref().and_then(|d| d.wants_text.as_deref()) {
            Some(w) => normalize_arabic_letters(sanitized).replace(w, " "),
            None => sanitized.to_string(),
        };
        // 1. property type
        let mut property_type = self.detect_property_type(&type_text).or_else(|| title_san.and_then(|t| self.detect_property_type(t)));

        // 2. status
        let mut status = self.detect_status(raw);
        let desc_has_sale = raw.contains("بيع")
            || raw.contains("للبيع")
            || raw.to_ascii_lowercase().contains("vendre")
            || raw.to_ascii_lowercase().contains("for sale");
        if status == "متوفر" && !desc_has_sale {
            if let Some(t) = title_san {
                status = self.detect_status(t);
            }
        }

        // 3. location
        let (mut location, mut wilaya, mut location_level) = self.detect_location(raw);
        if location.is_none() {
            if let Some(t) = title_san {
                let fallback = self.detect_location(t);
                if fallback.0.is_some() {
                    location = fallback.0;
                    wilaya = fallback.1;
                    location_level = fallback.2;
                }
            }
        }

        // 4. area (an empty name, then the description as given)
        let mut area_m2 = self.parse_area(description);
        let mut area_source = area_m2.map(|_| "text");
        let mut title_ambiguous = false;
        if let (Some(lx), Some(a), Some(t)) = (&self.lexicon, area_m2, title) {
            // 2.5.0: when the title gives another area and the description's number reads as a
            // part of the property (a deed's share, a frontage, a building on land, a price),
            // the title's area is the property's. Without a title nothing changes.
            if let (Some(ta), _) = details::title_area(t) {
                let land = lx.property_type(&type_text).and_then(|t| lx.group(t)).is_some_and(|g| g == "land");
                if (ta - a).abs() > 1e-9 && details::is_part_area(description, a, land) {
                    area_m2 = None;
                    area_source = None;
                }
            }
        }
        if let (true, None, Some(t)) = (self.lexicon.is_some(), area_m2, title) {
            let (a, ambiguous) = details::title_area(t);
            if a.is_some() {
                area_m2 = a;
                area_source = Some("title");
            }
            title_ambiguous = ambiguous;
        }

        // 5. price
        let mut price_per_meter = self.per_meter.captures(&west).map(|c| parse_f(&c[1]));
        let decimal_text = to_west(&self.decimal_comma.replace_all(sanitized, "$1.$2"));
        let total_of = |t: &str| {
            self.compound_price(t).or_else(|| self.million.captures(t).map(|c| {
                let v = parse_f(&c[1].replace(',', "."));
                if self.milliard.is_match(&c[0]) {
                    v * 1000.0
                } else {
                    v
                }
            }))
        };
        let mut price_in_million = total_of(&decimal_text);
        let (mut price_kind, mut price_notes, mut price_plausible) = (None, Vec::new(), None);
        let lx_type = self.lexicon.as_ref().and_then(|lx| {
            lx.property_type(&type_text).or_else(|| title_san.and_then(|t| lx.property_type(t)))
        });
        if let Some(lx) = &self.lexicon {
            // 2.3.0: one price reader (price.rs, shared with the real-estate Expert) under the
            // price-word priority; price_per_meter in DA per m².
            let class = lx_type.or(property_type).and_then(|t| lx.group(t)).map(|g| if g == "land" { "ارض" } else { "منزل" });
            // line by line: a price word belongs to its own line (the normaliser joins lines)
            let lines = decimal_text.split('\n').map(normalize_arabic_letters).collect::<Vec<_>>().join("\n");
            match lx.prices(&lines, class) {
                Some(p) => {
                    price_in_million = p.total;
                    price_per_meter = p.per_meter;
                    price_kind = p.kind;
                    price_notes = p.notes;
                    price_plausible = p.plausible;
                }
                None => (price_in_million, price_per_meter, price_plausible) = lx.read_text(&lines, class),
            }
        }

        // 5b. 2.4.0: rooms, floors, built area, currency, ambiguity
        let mut details = None;
        if self.lexicon.is_some() {
            let mut d = details::read(description);
            if let Some(t) = title_san {
                if d.rooms.is_none() || d.floors.is_none() || !d.basement {
                    let td = details::read(t);
                    if d.rooms.is_none() {
                        d.rooms = td.rooms;
                    }
                    if d.floors.is_none() {
                        d.floors = td.floors;
                    }
                    if !d.basement {
                        d.basement = td.basement;
                    }
                }
            }
            // the area read first may be the built part ("المبني 117م"); the land is the other one
            if area_source == Some("text") {
                area_m2 = details::land_area(description, area_m2, d.built_area_m2);
                if area_m2.is_none() {
                    // the description named only the built part: the title may name the land
                    if let Some((Some(a), _)) = title.map(details::title_area) {
                        area_m2 = Some(a);
                        area_source = Some("title");
                    }
                }
            }
            d.area_source = area_m2.and(area_source);
            // 2.6.0: sells to buy, or accepts an exchange, and what the owner wants
            if let (Some(lx), Some(dt)) = (&self.lexicon, deal) {
                let wants = dt.wants_text.clone().unwrap_or_default();
                let (wants_type, wants_area_m2, wants_place) = if wants.is_empty() {
                    (None, None, None)
                } else {
                    (lx.property_type(&wants), self.parse_area(&wants), self.places.as_ref().and_then(|p| p.find(&wants)).map(|f| f.location))
                };
                d.deal = Some(details::Deal { text: dt, wants_type, wants_area_m2, wants_place });
            }
            if title_ambiguous && !d.ambiguous.contains(&"area") {
                d.ambiguous.push("area");
            }
            if d.currency != "DZD" {
                // a price in euros or dollars is not millions of centimes: nothing guessed
                price_in_million = None;
                price_per_meter = None;
                price_kind = None;
            }
            // two different prices under the same price word ("سعر 580 ... سعر 650")
            let chosen = price_in_million;
            if chosen.is_some() && price_notes.iter().any(|n| n.2 == "total" && Some(n.0) == price_kind && Some(n.1) != chosen) && !d.ambiguous.contains(&"price") {
                d.ambiguous.push("price");
            }
            details = Some(d);
        }

        // 6. phone
        let phone = self.parse_phone(raw).or_else(|| title_san.and_then(|t| self.parse_phone(t)));

        // 7. deed
        let mut deed_type = self.detect_deed(raw);
        if deed_type == "non_specifie" {
            if let Some(t) = title_san {
                deed_type = self.detect_deed(t);
            }
        }

        // 9. weak supervision (only when no rule fired) and confidence
        if property_type.is_none() {
            property_type = self.weak_property(js_trim(&type_text))
                .or_else(|| title_san.and_then(|t| self.weak_property(t)));
        }
        if self.lexicon.is_some() {
            // The word the record uses; otherwise the old reading, without inferred kinds:
            // farm clues (trees, an agricultural deed) are land, house clues are a house.
            property_type = lx_type.or(match property_type {
                Some("مزرعة") => Some("أرض"),
                Some("فيلا") => Some("منزل"),
                other => other,
            });
        }
        // JavaScript: `weakSup.property_type ? 0.88 : 0.60`; every voted label maps to a type
        let agreement = if property_type.is_some() { 0.88 } else { 0.60 };
        let truthy = |x: Option<f64>| x.is_some_and(|v| v != 0.0 && !v.is_nan());
        let supporting = truthy(area_m2) || truthy(price_in_million) || phone.as_ref().is_some_and(|p| !p.is_empty());
        let mut score = if property_type.is_some() { 0.88 } else { 0.45 };
        if supporting {
            score = f64::min(0.98, score + 0.05);
        }
        score = 0.70 * score + 0.30 * agreement;
        let mut confidence = (to_fixed4(score)).clamp(0.01, 0.99);

        if !self.promoted.is_empty() {
            let desc_norm = norm_ws(description);
            for rule in &self.promoted {
                if rule.text_norm == desc_norm {
                    match rule.field.as_str() {
                        "property_type" => {
                            property_type = rule.value.as_str().map(leak_static);
                        }
                        "status" => {
                            if let Some(s) = rule.value.as_str() {
                                status = leak_static(s);
                            }
                        }
                        "deed_type" => {
                            if let Some(s) = rule.value.as_str() {
                                deed_type = leak_static(s);
                            }
                        }
                        "location" => {
                            location = rule.value.as_str().map(String::from);
                        }
                        "area_m2" => {
                            area_m2 = rule.value.as_f64();
                        }
                        "price_in_million" => {
                            price_in_million = rule.value.as_f64();
                        }
                        "price_per_meter" => {
                            price_per_meter = rule.value.as_f64();
                        }
                        _ => {}
                    }
                    if confidence < 0.95 {
                        confidence = 0.95;
                    }
                }
            }
        }

        Extraction {
            property_type, status, deed_type, location, area_m2, price_in_million, price_per_meter, phone, confidence,
            wilaya, location_level, place_fields: self.places.is_some(),
            price_kind, price_notes, price_plausible, details, lexicon_fields: self.lexicon.is_some(),
            // Algeria-only colloquial price notes, from the Algerian lexicon's data.
            price_note: self.lexicon.as_ref().and_then(|lx| lx.colloquial_note(&decimal_text)),
            portions: details::portions(&west),
        }
    }
}

/// `Number(x.toFixed(4))` for the non-negative scores used here.
fn to_fixed4(x: f64) -> f64 {
    format!("{:.4}", x).parse().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_translation() {
        assert!(js(r"\d", false).is_match("7") && !js(r"\d", false).is_match("٧"));
        assert!(js(r"ارض\b", false).is_match("ارضA"), "JavaScript \\b is ASCII: a boundary only before an ASCII word char");
        assert!(!js(r"ارض\b", false).is_match("ارض للبيع"));
        assert!(js(r"a\sb", false).is_match("a\u{FEFF}b"));
        assert!(js(r"[\s.-]x", false).is_match("\u{3000}x"));
        assert!(js(r"فيلا|villa", true).is_match("VILLA"));
    }

    #[test]
    fn helpers() {
        assert_eq!(to_west("١٢٣،٤٫٥"), "123 4.5");
        assert_eq!(normalize_arabic_letters("  أَحمد\u{0640} \t مدرسة "), "احمد مدرسه");
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_len("😀a"), 3);
    }
}

#[cfg(test)]
mod compound_prices {
    use super::*;

    fn price(t: &str) -> Option<f64> {
        Rules::new().extract(t).price_in_million
    }

    #[test]
    fn milliard_with_a_remainder() {
        assert_eq!(price("منزل 110 متر عقد ملكية السعر مليار و250 مليون"), Some(1250.0));
        assert_eq!(price("سعر 3 مليار و 200 مليون عطاو 2 مليار و 500"), Some(3200.0));
        assert_eq!(price("طالب مليار و700"), Some(1700.0));
        assert_eq!(price("Ghardaïa, 1 milliard 300 millions, deux façades"), Some(1300.0));
        assert_eq!(price("prix 1 milliard 100 millions négociable"), Some(1100.0));
        assert_eq!(price("فيلا السومة 6 ملاير ونص"), Some(6500.0));
        assert_eq!(price("كركاس طالب 2 مليار ومية"), Some(2100.0));
        assert_eq!(price("طالب مليارين"), Some(2000.0));
        assert_eq!(price("13 غرفة\nسعر مليارو 800 م\nمبادلة"), Some(1800.0), "800 م after a milliard is millions");
        assert_eq!(price("فيلا 320 متر، 2 ملاير، 5 غرف وحديقة"), Some(2000.0), "5 غرف is not part of the price");
    }

    #[test]
    fn what_is_not_part_of_the_price() {
        assert_eq!(price("السعر 1.2 مليار\n2غرف + غرفة صلاة"), Some(1200.0), "next line");
        assert_eq!(price("3 مليار 200 متر"), Some(3000.0), "an area");
        assert_eq!(price("السعر 4 مليار"), Some(4000.0));
        assert_eq!(price("السعر 900 مليون"), Some(900.0), "no milliard: the 2.1 rule");
    }

    #[test]
    fn title_fallbacks_when_description_omits_fields() {
        let rules = Rules::new();
        let ex = rules.extract_titled("300 م طالب 3 مليار", Some("فيلا في وهران عقد مسجل"));
        assert_eq!(ex.property_type, Some("فيلا"));
        assert_eq!(ex.area_m2, Some(300.0));
        assert_eq!(ex.deed_type, "acte_notarie");
        assert_eq!(ex.location.as_deref(), Some("وهران"));
        // Description always wins when it specifies a value
        let ex2 = rules.extract_titled("شقة F3 للبيع 120م", Some("فيلا 300م للكراء"));
        assert_eq!(ex2.property_type, Some("شقة"));
        assert_eq!(ex2.status, "متوفر");
    }
}

#[cfg(test)]
mod re_gold_2026_11_30 {
    use super::*;

    fn rules() -> Rules {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lexicon/real-estate/");
        Rules::new()
            .with_lexicon(
                &std::fs::read_to_string(format!("{root}property-types.json")).unwrap(),
                &std::fs::read_to_string(format!("{root}prices.json")).unwrap(),
            )
            .unwrap()
    }

    #[test]
    fn decision_deeds_as_written() {
        let r = rules();
        for text in [
            "ارض 150م عقد استفادة",
            "ارض عقد استفاد",
            "ارض اريتي",
            "ارض العقد لاريتي",
            "ارض مستفيد الاول",
            "ارض عقد تنازل فلاحي",
            "ارض العقد اريتي",
        ] {
            assert_eq!(r.extract(text).deed_type, "decision_attribution", "{text}");
        }
        assert_eq!(r.extract("منزل 50م العقد بوتكي في طور الكارني").deed_type, "acte_notarie");
    }

    #[test]
    fn areas_from_the_real_errors() {
        let r = rules();
        assert_eq!(r.parse_area("ارض ناحية 2 اهكتار"), Some(20000.0));
        assert_eq!(r.parse_area("ارض 1000م\nعقد عرفي\n15 * 66 قيس الارض"), Some(1000.0));
        assert_eq!(r.parse_area("ارض 250م\n18 *14 على شارع عرضه 4 امتار"), Some(250.0));
        assert_eq!(r.parse_area("محل 70 م +سدة 70 م بمساحة 100م"), Some(100.0));
        assert_eq!(r.parse_area("ارض عوقبة 140\nعقد مسجل ناقص"), Some(140.0));
        assert_eq!(r.parse_area("منزل ناحية عطروش 120\nعقد 40م بوتكي"), Some(120.0));
        assert_eq!(r.parse_area("14 م على 14 عرفي"), Some(196.0));
    }

    #[test]
    fn the_wants_clause_is_not_the_type() {
        let r = rules();
        assert_eq!(r.extract("سعر 6 للمتر\n2 فصاد\nمبادلة بمنزل نضيف").property_type, Some("أرض"));
        assert_eq!(r.extract("زوج غرجات 165م\nعطاو 12 طالب 15 يقبل المبادلة بمنزل").property_type, Some("كراج"));
        assert_eq!(r.extract("ارض ناحية لعديرة\n2 فصاد\nمبادلة بمنزل").property_type, Some("أرض"));
        assert_eq!(r.extract("وسط الدار+تيراس 4 غرف 3 فصاد بوتيكي").property_type, Some("منزل"));
        assert_eq!(r.extract("منزل فيه حوش + كاراج غير مسقف").property_type, Some("منزل + كراج"));
    }
}
