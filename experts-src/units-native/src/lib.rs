//! Unit conversion: area, length and Algerian money, in Arabic / Darija, French and English.
//!
//! "حول 2 هكتار الى متر مربع" -> 2 ha = 20,000 m²
//! "3 مليار بالدينار"          -> 3 مليار (سنتيم) = 30,000,000 DA
//! "how many hectares is 15000 m2" -> 15,000 m² = 1.5 ha
//!
//! Colloquial Algerian money: "مليون" and "مليار" count centimes (1 مليون = 10,000 DA,
//! 1 مليار = 10,000,000 DA) unless followed by a dinar unit ("مليون دج" = 1,000,000 DA).
//! "متر" alone is read as m² (how it is used for land and flats) unless the other unit is a
//! length.

use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dim {
    Area,
    Length,
    Money,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unit {
    pub id: &'static str,
    pub label: &'static str,
    pub dim: Dim,
    /// value in the base unit (m², m, DA) of one of this unit
    pub factor: f64,
}

const fn u(id: &'static str, label: &'static str, dim: Dim, factor: f64) -> Unit {
    Unit { id, label, dim, factor }
}

const M2: Unit = u("m2", "m²", Dim::Area, 1.0);
const HA: Unit = u("ha", "ha", Dim::Area, 10_000.0);
const ARE: Unit = u("are", "are", Dim::Area, 100.0);
const KM2: Unit = u("km2", "km²", Dim::Area, 1_000_000.0);
const SQFT: Unit = u("sqft", "sq ft", Dim::Area, 0.092_903_04);
const M: Unit = u("m", "m", Dim::Length, 1.0);
const KM: Unit = u("km", "km", Dim::Length, 1000.0);
const CM: Unit = u("cm", "cm", Dim::Length, 0.01);
const DA: Unit = u("da", "DA", Dim::Money, 1.0);
const CENTIME: Unit = u("centime", "centime", Dim::Money, 0.01);
const MILLION: Unit = u("million_centimes", "مليون (سنتيم)", Dim::Money, 10_000.0);
const MILLIARD: Unit = u("milliard_centimes", "مليار (سنتيم)", Dim::Money, 10_000_000.0);
const MILLION_DA: Unit = u("million_da", "مليون DA", Dim::Money, 1_000_000.0);
const MILLIARD_DA: Unit = u("milliard_da", "مليار DA", Dim::Money, 1_000_000_000.0);

/// Word(s) -> unit, on normalised text. Longest phrases are tried first.
const LEXICON: &[(&str, Unit)] = &[
    ("متر مربع", M2), ("مترمربع", M2), ("امتار مربعه", M2), ("square meters", M2), ("square meter", M2), ("square metres", M2),
    ("square metre", M2), ("metres carres", M2), ("metre carre", M2), ("metres carre", M2), ("sq m", M2), ("sqm", M2), ("m2", M2), ("m²", M2),
    ("م2", M2), ("م²", M2),
    ("كيلومتر مربع", KM2), ("square kilometers", KM2), ("square kilometer", KM2), ("kilometres carres", KM2), ("kilometre carre", KM2), ("km2", KM2), ("km²", KM2), ("كم2", KM2),
    ("square feet", SQFT), ("square foot", SQFT), ("pieds carres", SQFT), ("pied carre", SQFT), ("sqft", SQFT), ("ft2", SQFT),
    ("هكتارات", HA), ("هكتارين", HA), ("هكتار", HA), ("hectares", HA), ("hectare", HA), ("ha", HA),
    ("ares", ARE), ("are", ARE), ("ار", ARE),
    ("كيلومترات", KM), ("كيلومتر", KM), ("كم", KM), ("kilometres", KM), ("kilometre", KM), ("kilometers", KM), ("kilometer", KM), ("km", KM),
    ("سنتيمتر", CM), ("سم", CM), ("centimetres", CM), ("centimetre", CM), ("centimeters", CM), ("centimeter", CM), ("cm", CM),
    // "متر" / "meter" alone: area by default (land, flats), length if the other unit is one
    ("امتار", M2), ("مترين", M2), ("متر", M2), ("م", M2), ("metres", M2), ("metre", M2), ("meters", M2), ("meter", M2), ("m", M2),
    ("دنانير", DA), ("دينار", DA), ("دج", DA), ("dinars", DA), ("dinar", DA), ("dzd", DA), ("da", DA),
    ("سنتيمات", CENTIME), ("سنتيم", CENTIME), ("سانتيم", CENTIME), ("centimes", CENTIME), ("centime", CENTIME),
    ("ملايين", MILLION), ("ملاين", MILLION), ("مليون", MILLION), ("millions", MILLION), ("million", MILLION),
    ("مليارات", MILLIARD), ("ملايير", MILLIARD), ("ملاير", MILLIARD), ("مليار", MILLIARD), ("milliards", MILLIARD), ("milliard", MILLIARD),
    ("billions", MILLIARD), ("billion", MILLIARD),
];
const THOUSAND: &[&str] = &["الف", "الاف", "mille", "thousand", "k"];
/// Words that ask for a conversion when no target unit is named ("كم", "combien", ...).
const ASK: &[&str] = &["convert", "conversion", "convertir", "convertis", "convertit", "transformer", "transforme", "turn",
                       "حول", "حولي", "تحويل", "كم", "شحال", "قداش", "combien", "how", "what", "whats", "يساوي", "تساوي", "يجي", "يجيو"];
/// "of" between a number word and its unit ("milliard de centimes").
const OF: &[&str] = &["de", "of", "d"];

/// Lower case, Arabic letter variants unified, Latin accents removed, Arabic-Indic digits
/// to ASCII, punctuation (except the decimal point / comma between digits) to spaces, and
/// digits split from letters ("2ha" -> "2 ha").
pub fn normalize(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut prev: Option<char> = None;
    for (i, &c) in chars.iter().enumerate() {
        let c = match c {
            '\u{064B}'..='\u{0652}' | '\u{0640}' => continue,
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            '٠'..='٩' => char::from_u32('0' as u32 + (c as u32 - '٠' as u32)).unwrap(),
            '٫' => '.',
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        };
        let next_digit = chars.get(i + 1).map(|n| n.is_ascii_digit() || ('٠'..='٩').contains(n)).unwrap_or(false);
        let keep = c.is_alphanumeric() || c == '²' || (matches!(c, '.' | ',') && prev.is_some_and(|p| p.is_ascii_digit()) && next_digit);
        if !keep {
            out.push(' ');
            prev = Some(' ');
            continue;
        }
        if let Some(p) = prev {
            if (p.is_ascii_digit() && c.is_alphabetic()) || (p.is_alphabetic() && c.is_ascii_digit() && !"m²mkc".contains(p)) {
                out.push(' ');
            }
        }
        out.extend(c.to_lowercase());
        prev = Some(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_article(tok: &str) -> Option<&str> {
    ["بال", "لل", "ال", "ب", "ل"].iter().find_map(|p| tok.strip_prefix(p)).filter(|r| r.chars().count() >= 1)
}

/// Unit mentions: (token index, tokens used, unit, written with a preposition / article
/// such as "بالدينار" = "in dinars", which marks a target unit).
fn units_in(toks: &[&str]) -> Vec<(usize, usize, Unit, bool)> {
    let mut out = Vec::new();
    let mut i = 0;
    'outer: while i < toks.len() {
        for len in (1..=3).rev() {
            if i + len > toks.len() {
                continue;
            }
            let phrase = toks[i..i + len].join(" ");
            let stripped = strip_article(toks[i]).map(|r| std::iter::once(r).chain(toks[i + 1..i + len].iter().copied()).collect::<Vec<_>>().join(" "));
            for (p, prefixed) in std::iter::once((phrase.clone(), false)).chain(stripped.map(|s| (s, true))) {
                if let Some((_, unit)) = LEXICON.iter().find(|(w, _)| *w == p) {
                    // "كم" is "how many" unless a number comes right before it ("5 كم")
                    if p == "كم" && (i == 0 || parse_number(toks[i - 1]).is_none()) {
                        continue;
                    }
                    out.push((i, len, *unit, prefixed));
                    i += len;
                    continue 'outer;
                }
            }
        }
        i += 1;
    }
    out
}

fn parse_number(tok: &str) -> Option<f64> {
    tok.replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    pub value: f64,
    pub from: Unit,
    pub to: Unit,
    pub result: f64,
}

/// Readable number: thousands separated, at most 6 significant decimals.
pub fn fmt(v: f64) -> String {
    let r = (v * 1e6).round() / 1e6;
    let (int, frac) = (r.trunc().abs() as u128, r.fract().abs());
    let digits = int.to_string();
    let mut s = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            s.push(',');
        }
        s.push(ch);
    }
    if frac > 0.0 {
        let f = format!("{frac:.6}");
        s.push_str(f.trim_start_matches('0').trim_end_matches('0'));
    }
    if r < 0.0 {
        s.insert(0, '-');
    }
    s
}

impl Conversion {
    pub fn to_json(&self) -> Value {
        json!({"value": self.value, "from": self.from.label, "to": self.to.label, "result": (self.result * 1e6).round() / 1e6,
               "answer": format!("{} {} = {} {}", fmt(self.value), self.from.label, fmt(self.result), self.to.label)})
    }
}

/// Find "<number> <unit>" and convert it to the other unit mentioned (or a sensible default).
pub fn convert(text: &str) -> Option<Conversion> {
    let norm = normalize(text);
    let toks: Vec<&str> = norm.split(' ').filter(|t| !t.is_empty()).collect();
    let units = units_in(&toks);
    // the source: the first unit directly after a number (optionally "الف" between)
    let mut source: Option<(usize, f64, Unit, bool)> = None; // (index in `units`, value, unit, next unit absorbed)
    for (k, &(i, len, unit, _)) in units.iter().enumerate() {
        if i == 0 {
            continue;
        }
        let (mut value, mut j) = (None, i - 1);
        let mut mult = 1.0;
        if THOUSAND.contains(&toks[j]) && j > 0 {
            mult = 1000.0;
            j -= 1;
        }
        if let Some(v) = parse_number(toks[j]) {
            value = Some(v * mult);
        }
        if let Some(v) = value {
            // "مليون دج" / "مليار دينار": millions / billions of dinars, not centimes
            let next = units.get(k + 1).filter(|&&(ni, _, _, pre)| !pre && (ni == i + len || (ni == i + len + 1 && OF.contains(&toks[i + len]))));
            let (unit, absorbed) = match (unit.id, next) {
                ("million_centimes", Some(&(_, _, nu, _))) if nu.id == "da" => (MILLION_DA, true),
                ("milliard_centimes", Some(&(_, _, nu, _))) if nu.id == "da" => (MILLIARD_DA, true),
                // "milliard de centimes", "مليون سنتيم": the centimes only spell out the unit
                ("million_centimes" | "milliard_centimes", Some(&(_, _, nu, _))) if nu.id == "centime" => (unit, true),
                _ => (unit, false),
            };
            source = Some((k, v, unit, absorbed));
            break;
        }
    }
    let (k, value, mut from, absorbed) = source?;
    let skip = if absorbed { k + 1 } else { k };
    // the target: another unit of a compatible dimension, before or after the quantity
    let others = units.iter().enumerate().filter(|(n, _)| *n != k && *n != skip).map(|(_, &(_, _, u, _))| u);
    let mut to = None;
    for cand in others {
        let cand = if cand.id == "m2" && from.dim == Dim::Length { M } else { cand };
        let fixed_from = if from.id == "m2" && cand.dim == Dim::Length { M } else { from };
        if cand.dim == fixed_from.dim && cand.id != fixed_from.id {
            from = fixed_from;
            to = Some(cand);
            break;
        }
    }
    // Answer only a request for a conversion: a target unit, or a word asking for one. A
    // plot size inside another question ("un terrain de 200 m² vers Bounoura ?") is not one.
    if to.is_none() && !toks.iter().any(|t| ASK.contains(t)) {
        return None;
    }
    let to = to.unwrap_or(match from.dim {
        Dim::Area if from.id == "m2" => HA,
        Dim::Area => M2,
        Dim::Length if from.id == "m" => KM,
        Dim::Length => M,
        Dim::Money if from.id == "da" => MILLION,
        Dim::Money => DA,
    });
    Some(Conversion { value, from, to, result: value * from.factor / to.factor })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(t: &str) -> (f64, &'static str, &'static str, f64) {
        let r = convert(t).unwrap_or_else(|| panic!("no conversion in {t:?}"));
        (r.value, r.from.id, r.to.id, (r.result * 1e6).round() / 1e6)
    }

    #[test]
    fn area() {
        assert_eq!(c("حول 2 هكتار الى متر مربع"), (2.0, "ha", "m2", 20000.0));
        assert_eq!(c("how many hectares is 15000 m2"), (15000.0, "m2", "ha", 1.5));
        assert_eq!(c("convertir 3,5 ha en m²"), (3.5, "ha", "m2", 35000.0));
        assert_eq!(c("1200م كم هكتار"), (1200.0, "m2", "ha", 0.12));
        assert_eq!(c("2 km² to hectares"), (2.0, "km2", "ha", 200.0));
        assert_eq!(c("500 square feet in square meters"), (500.0, "sqft", "m2", 46.45152));
    }

    #[test]
    fn money() {
        assert_eq!(c("3 مليار بالدينار"), (3.0, "milliard_centimes", "da", 30_000_000.0));
        assert_eq!(c("شحال 1500 مليون بالدينار"), (1500.0, "million_centimes", "da", 15_000_000.0));
        assert_eq!(c("2 مليون دج كم مليار"), (2.0, "million_da", "milliard_centimes", 0.2));
        assert_eq!(c("250000 DA en millions"), (250000.0, "da", "million_centimes", 25.0));
        assert_eq!(c("25 الف دج بالسنتيم"), (25000.0, "da", "centime", 2_500_000.0));
        assert_eq!(c("Je veux convertir 1,2 milliard de centimes en dinars"), (1.2, "milliard_centimes", "da", 12_000_000.0));
        assert_eq!(c("450 مليون سنتيم كم دينار"), (450.0, "million_centimes", "da", 4_500_000.0));
    }

    #[test]
    fn length_and_defaults() {
        assert_eq!(c("5 km en metres"), (5.0, "km", "m", 5000.0));
        assert_eq!(c("3 هكتار كم"), (3.0, "ha", "m2", 30000.0));
        assert_eq!(c("how much is 40000 m2"), (40000.0, "m2", "ha", 4.0));
        // a quantity without a request to convert it is not a conversion
        assert!(convert("Auriez-vous un terrain constructible de 200 m² vers Bounoura ?").is_none());
        assert!(convert("3 هكتار").is_none());
    }

    #[test]
    fn nothing_to_convert() {
        assert!(convert("write me a poem").is_none());
        assert!(convert("hectares and meters").is_none());
    }

    #[test]
    fn readable_numbers() {
        assert_eq!(fmt(30_000_000.0), "30,000,000");
        assert_eq!(fmt(0.12), "0.12");
        assert_eq!(fmt(46.45152), "46.45152");
    }
}
