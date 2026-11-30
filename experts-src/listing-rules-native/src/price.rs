//! Algerian property prices as people write them. The one price reader: listing-rules 2.3.0
//! (under the price-word priority of `lexicon.rs`) and the real-estate Expert both use it.
//! Moved here from experts-src/real-estate/src/price.rs on 2026-11-24.
//!
//! Per m² in DA (`price_per_meter_da`): one digit = millions of centimes ("4 للمتر" =
//! 40,000 DA, owner 2026-11-23), two digits = thousands ("25 للمتر" = 25,000), more = as
//! written; "N الف للمتر" = N thousand.
//!
//! Units (centimes count): 1 مليون = 10,000 DA, 1 مليار = 1,000 مليون. Output is always
//! `price_in_million` (total) or `price_per_meter` (DA per m²).
//!
//! Prices written WITHOUT a unit ("طالب 12") follow the agency convention confirmed by the
//! user on 2026-11-19 (seen in the CRM notes and real listings):
//!
//! | digits            | built (منزل، فيلا، شقة، محل، كركاس) | land            |
//! |-------------------|-------------------------------------|-----------------|
//! | 1 digit / decimal | مليار (1.2 = 1,200 M)               | مليار           |
//! | 2                 | tenths of a مليار (12 = 1,200 M)    | thousands DA/m² |
//! | 3                 | مليون (220 = 220 M)                 | مليون           |
//! | 4                 | مليون (2750 = 2,750 M)              | DA/m²           |
//! | 5+                | DA/m²                               | DA/m²           |
//!
//! A shorthand reading is checked against the area when one is written: if the implied
//! price per m² is implausible the value is still returned, flagged `plausible: false`
//! with a lower confidence, so the Core reports it as uncertain instead of trusting it.

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let m = match c {
            '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap(),
            '۰'..='۹' => char::from_digit(c as u32 - '۰' as u32, 10).unwrap(),
            'أ' | 'إ' | 'آ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            '\u{0640}' | '\u{064B}'..='\u{065F}' => continue,
            '٫' => '.',
            c => c,
        };
        out.extend(m.to_lowercase());
    }
    // "3,5 مليار" is a decimal; "1,500,000" groups thousands.
    static DEC: OnceLock<Regex> = OnceLock::new();
    let dec = DEC.get_or_init(|| Regex::new(r"(\d),(\d{1,2})(\D|$)").unwrap());
    let out = dec.replace_all(&out, "$1.$2$3").to_string();
    static THOU: OnceLock<Regex> = OnceLock::new();
    // "12 000 000" or "1,500,000": groups of 3 after a first group of 1 to 3 digits, merged
    // in one pass. A phone written "0662 666 248" starts with 4 digits and is left alone, and
    // so is a number glued to a letter ("F4، 800 مليون" is an F4 for 800 مليون, not 4800).
    let thou = THOU.get_or_init(|| Regex::new(r"(^|[^\d\p{L}])(\d{1,3}(?:[, ]\d{3})+)(\D|$)").unwrap());
    thou.replace_all(&out, |c: &regex::Captures| format!("{}{}{}", &c[1], c[2].replace([',', ' '], ""), &c[3])).to_string()
}

const BUILT: &[&str] = &["منزل", "دار", "فيلا", "شقه", "محل", "حانوت", "كركاس", "كاركاس", "بنايه", "عماره", "حوش", "f2", "f3", "f4", "f5", "villa", "maison", "appartement", "local", "duplex", "house", "apartment", "flat", "shop"];
const LAND: &[&str] = &["ارض", "قطعه", "بقعه", "terrain", "land", "plot", "هكتار", "فلاحيه"];

/// "built", "land" or "unknown", from the text (or an explicit property type).
pub fn property_class(text: &str, explicit: Option<&str>) -> &'static str {
    let t = normalize(explicit.unwrap_or(text));
    let first = |list: &[&str]| list.iter().filter_map(|w| t.find(w)).min();
    match (first(BUILT), first(LAND)) {
        (Some(b), Some(l)) => if b < l { "built" } else { "land" },
        (Some(_), None) => "built",
        (None, Some(_)) => "land",
        _ => "unknown",
    }
}

fn area_m2(t: &str) -> Option<f64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)\s*(?:م²|م2|متر مربع|متر|م|m²|m2|m)(?:\b|[^\p{L}]|$)").unwrap());
    re.captures_iter(t).filter_map(|c| c[1].parse::<f64>().ok()).find(|v| *v >= 10.0 && *v < 1_000_000.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Price {
    pub price_in_million: Option<f64>,
    pub price_per_meter: Option<f64>,
    pub price_per_meter_da: Option<f64>,
    pub note: String,
    /// "unit" (written with a unit), "shorthand" (unitless, by convention) or "per_meter".
    pub reading: &'static str,
    pub plausible: Option<bool>,
    pub confidence: f64,
}

impl Price {
    pub fn to_json(&self) -> Value {
        json!({"price_in_million": self.price_in_million, "price_per_meter": self.price_per_meter,
               "price_per_meter_da": self.price_per_meter_da, "note": self.note,
               "reading": self.reading, "plausible": self.plausible, "confidence": self.confidence})
    }
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Read the asking price of one listing. `kind` overrides the property class detection.
///
/// `price_per_meter` keeps the number as written ("4 للمتر" = 4, read as thousands DA by
/// the Engine convention), the same contract as listing-rules; `price_per_meter_da` is
/// the value in DA per m².
pub fn parse(text: &str, kind: Option<&str>) -> Option<Price> {
    static RES: OnceLock<[Regex; 6]> = OnceLock::new();
    let [per_meter, billion, million, dinars, unitless, half] = RES.get_or_init(|| {
        [
            // A per-square-metre price may carry its own scale: "15 مليون / م²" = 150,000 DA/m².
            Regex::new(r"(\d+(?:\.\d+)?)\s*(الف|ألف|k|دج|da|dzd)?\s*(مليون|ملاين|ملايين|millions?|مليار|milliards?)?\s*(?:للمترا?|لمترا?|للمتر المربع|/\s*m2|/\s*m²|/\s*م2|/\s*م²|le m2|le m²|par m2|per m2|per sqm)").unwrap(),
            Regex::new(r"(\d+(?:\.\d+)?)?\s*(?:مليارين|ملياران|مليار|ملاير|ميليار|milliards?|billions?|mds?\b)(?:[ \t]*(و|et|and)?[ \t]*(نصف|نص|ربع|ميه|ميا|مئه|\d+(?:\.\d+)?)(\s*(?:مليون|ملاين|millions?|م2|m2|m²|م²|متر|فصاد|m\b))?)?").unwrap(),
            // "مليون" written out, or the bare "م" right after a price word ("طالب 350 م"):
            // elsewhere "6 م" is a street width or an area.
            Regex::new(r"(\d+(?:\.\d+)?)\s*(?:مليون|ملبيون|ملايين|ملاين|مليو|millions?)|(?:طالب|السعر|سعر|بسعر|الثمن)\s*[:=]?\s*(\d{2,4}(?:\.\d+)?)\s*م(?:\s|$|،|,|قابل)").unwrap(),
            // "15 M DA": the millions written as a letter M before the currency.
            Regex::new(r"(\d+(?:\.\d+)?)\s*([Mm]|million|millions?|مليون|ملاين)?\s*(?:دج|دينار|(?i:da|dzd|dinars?))(?:$|[^\p{L}])").unwrap(),
            Regex::new(r"(?:طالب|طالبه|السعر المطلوب|السعر|سعر|الثمن|الثمن المطلوب|prix|price|بسعر)\s*[:=]?\s*(\d+(?:\.\d+)?)(\s*[\p{L}]+)?").unwrap(),
            Regex::new(r"(?:مليار|milliard)\s*(?:و\s*)?(?:نص|نصف|et demi)").unwrap(),
        ]
    });
    let t = normalize(text);
    let mut notes = Vec::new();
    // Per m², as written.
    let pm_first = per_meter.captures(&t);
    let pm_start = pm_first.as_ref().map(|c| c.get(0).unwrap().start());
    let mut ppm: Option<(f64, f64)> = pm_first.and_then(|c| {
        let v: f64 = c[1].parse().ok()?;
        let thousands = c.get(2).is_some_and(|u| ["الف", "ألف", "k"].contains(&u.as_str()));
        // "15 مليون / م²": the million is written before the slash and belongs to the per-m² price.
        let scale = c.get(3).map(|m| m.as_str()).unwrap_or("");
        notes.push(c[0].trim().to_string());
        Some((v, if scale.contains("مليار") || scale.contains("milliard") {
            v * 10_000_000.0
        } else if !scale.is_empty() {
            v * 10_000.0
        } else if thousands { v * 1000.0 } else if v < 10.0 { v * 10_000.0 } else if v < 100.0 { v * 1000.0 } else { v }))
    });
    // Total, written with a unit.
    let mut pim: Option<f64> = None;
    if let Some(c) = billion.captures(&t) {
        let base: f64 = c.get(1).map_or(Some(1.0), |m| m.as_str().parse().ok())?;
        let base = if c[0].contains("مليارين") || c[0].contains("ملياران") { 2.0 } else { base };
        // The part after the milliard: "و200 مليون", "et 500", "2 milliards 400", "ومية"
        // (100). Without "و/et" it counts only when no unit of length follows ("3 مليار
        // 200 متر" is an area).
        let unit = c.get(4).map(|u| u.as_str().trim()).unwrap_or("");
        // "1.2 مليار 2غرف": a number glued to a word is not part of the price.
        let after = &t[c.get(0).unwrap().end()..];
        let glued = c.get(4).is_none() && after.chars().next().is_some_and(char::is_alphabetic);
        // "2 ملاير، 5 غرف": no "و/et", no "مليون", and a word after the number: not the price.
        let stray = c.get(2).is_none() && c.get(4).is_none() && after.trim_start().chars().next().is_some_and(char::is_alphabetic);
        let length_unit = !unit.is_empty() && !["مليون", "ملاين"].contains(&unit) && !unit.starts_with("million");
        let extra = match (c.get(2).is_some(), c.get(3).map(|m| m.as_str())) {
            (_, Some(_)) if length_unit || glued || stray => 0.0,
            (_, Some("نص")) | (_, Some("نصف")) => 500.0,
            (_, Some("ربع")) => 250.0,
            (_, Some("ميه")) | (_, Some("ميا")) | (_, Some("مئه")) => 100.0,
            (_, Some(n)) => n.parse::<f64>().ok().filter(|v| *v < 1000.0).unwrap_or(0.0),
            (_, None) if half.is_match(&t) => 500.0,
            _ => 0.0,
        };
        pim = Some(round2(base * 1000.0 + extra));
        notes.push(c[0].trim().to_string());
    } else if let Some((c, v)) = million.captures(&t).and_then(|c| {
        let v: f64 = c.get(1).or(c.get(2))?.as_str().parse().ok()?;
        // "15 مليون/م²": the same number already read as a per-m² price is not a total.
        if ppm.is_some() && pm_start == Some(c.get(0).unwrap().start()) {
            return None;
        }
        (v >= 1.0).then_some((c, v))
    }) {
        // "15 million DA": the million counts dinars, not millions of centimes (v * 1e6 DA).
        let after = t[c.get(0).unwrap().end()..].trim_start().to_string();
        let in_dinars = ["da", "dzd", "دج", "دينار"].iter().any(|x| after.starts_with(x));
        pim = Some(if in_dinars { round2(v * 100.0) } else { v });
        notes.push(c[0].trim().to_string());
    } else if let Some(c) = dinars.captures(&t) {
        let written: f64 = c[1].parse().ok()?;
        // "15 M DA" writes the millions with the letter M.
        let v = if c.get(2).is_some() { written * 1_000_000.0 } else { written };
        // Under 1,000,000 DA (100 مليون) a dinar amount is a price per m², not a total.
        if v >= 1_000_000.0 {
            pim = Some(round2(v / 10_000.0));
        } else if ppm.is_none() && v >= 300.0 {
            ppm = Some((v, v));
        }
        notes.push(c[0].trim().to_string());
    }
    if pim.is_some() || ppm.is_some() {
        return Some(Price { price_in_million: pim, price_per_meter: ppm.map(|p| p.0), price_per_meter_da: ppm.map(|p| p.1),
                            note: notes.join(" | "), reading: if pim.is_some() { "unit" } else { "per_meter" }, plausible: None, confidence: 0.9 });
    }
    let c = unitless.captures(&t)?;
    // "السعر 12000 على 3اشهر": a rent period, not a sale price per m².
    {
        let after = &t[c.get(0).unwrap().end()..];
        static RENT: OnceLock<Regex> = OnceLock::new();
        let rent = RENT.get_or_init(|| Regex::new(r"^\s*\d+\s*(?:اشهر|شهور)").unwrap());
        if rent.is_match(after) {
            return None;
        }
    }
    // A word right after the number that is a unit or a count ("طالب 3 غرف") is not a price.
    if let Some(w) = c.get(2) {
        let w = w.as_str().trim();
        // "م" (metres) must be the whole word: "طالب 12 مع باباز" is a price.
        if w == "م" || ["غرف", "غرفه", "طوابق", "واجهات", "فصاد", "جيهات", "اشهر", "سنوات", "ans", "pieces", "pièces"].iter().any(|u| w.starts_with(u)) {
            return None;
        }
    }
    let raw = &c[1];
    let v: f64 = raw.parse().ok()?;
    let digits = raw.split('.').next().unwrap_or("").len();
    let class = property_class(text, kind);
    let built = class != "land"; // unknown reads like built: the CRM's houses dominate
    let (pim, ppm) = match (digits, raw.contains('.'), built) {
        (_, true, _) | (1, _, _) => (Some(v * 1000.0), None),
        (2, _, true) => (Some(v * 100.0), None),
        (2, _, false) => (None, Some((v, v * 1000.0))),
        (3, _, _) => (Some(v), None),
        (4, _, true) => (Some(v), None),
        _ => (None, Some((v, v))),
    };
    let area = area_m2(&t);
    let (lo, hi) = if built { (5_000.0, 600_000.0) } else { (1_000.0, 400_000.0) };
    let plausible = match (pim, ppm, area) {
        (Some(p), _, Some(a)) => Some((lo..=hi).contains(&(p * 10_000.0 / a))),
        (_, Some((_, da)), _) => Some((lo..=hi).contains(&da)),
        _ => None,
    };
    let confidence = match (class, plausible) {
        (_, Some(false)) => 0.4,
        ("unknown", _) => 0.6,
        _ => 0.75,
    };
    Some(Price { price_in_million: pim.map(round2), price_per_meter: ppm.map(|p| p.0), price_per_meter_da: ppm.map(|p| p.1),
                 note: c[0].trim().to_string(), reading: "shorthand", plausible, confidence })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pim(t: &str) -> Option<f64> {
        parse(t, None).and_then(|p| p.price_in_million)
    }
    fn ppm(t: &str) -> Option<f64> {
        parse(t, None).and_then(|p| p.price_per_meter)
    }
    fn ppm_da(t: &str) -> Option<f64> {
        parse(t, None).and_then(|p| p.price_per_meter_da)
    }

    /// The expressions the requirements list explicitly (2026-11-30).
    #[test]
    fn required_price_expressions() {
        assert_eq!(pim("مليار ونصف"), Some(1500.0));
        assert_eq!(pim("2 مليار و500 مليون"), Some(2500.0));
        assert_eq!(pim("2.5 billion"), Some(2500.0));
        assert_eq!(pim("250 million"), Some(250.0));
        assert_eq!(pim("250 مليون"), Some(250.0));
        assert_eq!(pim("15000000 دج"), Some(1500.0));
        assert_eq!(pim("15000000 DA"), Some(1500.0));
        assert_eq!(pim("15000000 DZD"), Some(1500.0));
        assert_eq!(ppm_da("15 مليون للمتر"), Some(150000.0));
        assert_eq!(ppm_da("15 مليون / م²"), Some(150000.0));
        assert_eq!(pim("15 مليون / م²"), None, "a per-m² price is not a total");
        assert_eq!(pim("15 M DA"), Some(1500.0));
    }

    #[test]
    fn written_units() {
        assert_eq!(pim("فيلا للبيع السعر مليار و600 مليون"), Some(1600.0));
        assert_eq!(pim("طالب 3.5 مليار"), Some(3500.0));
        assert_eq!(pim("prix 3,5 milliards"), Some(3500.0));
        assert_eq!(pim("مليار ونص"), Some(1500.0));
        assert_eq!(pim("طالب مليارين"), Some(2000.0));
        assert_eq!(pim("السعر 900 مليون"), Some(900.0));
        assert_eq!(pim("prix 850 millions"), Some(850.0));
        assert_eq!(pim("12 000 000 دج"), Some(1200.0));
        assert_eq!(ppm("21000 للمترا"), Some(21000.0));
        assert_eq!(ppm("طالب 30 ألف للمتر"), Some(30.0));
        assert_eq!(parse("طالب 30 ألف للمتر", None).unwrap().price_per_meter_da, Some(30000.0));
        assert_eq!(ppm("25 للمتر"), Some(25.0));
        assert_eq!(parse("25 للمتر", None).unwrap().price_per_meter_da, Some(25000.0));
        assert_eq!(parse("طالب 4 للمتر", None).unwrap().price_per_meter_da, Some(40000.0), "one digit = millions (owner 2026-11-23)");
        assert_eq!(ppm("2700 لمتر"), Some(2700.0));
        assert_eq!(pim("سعر 3 مليار و 200 مليون عطاو 2 مليار و 500"), Some(3200.0));
        assert_eq!(pim("مليار و 100 مليون"), Some(1100.0));
        assert_eq!(pim("Terrain 1200 m², prix 2 milliards 400"), Some(2400.0));
        assert_eq!(pim("Maison 140m², 1 milliard 100"), Some(1100.0));
        assert_eq!(pim("كركاس R+2 طالب 2 مليار ومية"), Some(2100.0));
        assert_eq!(pim("13 غرفة\nسعر مليارو 800 م\nمبادلة"), Some(1800.0), "800 م after a milliard is millions");
        assert_eq!(pim("فيلا 320 متر، 2 ملاير، 5 غرف وحديقة"), Some(2000.0), "5 غرف is not part of the price");
        assert_eq!(pim("فيلا السومة 6 ملاير ونص"), Some(6500.0));
        assert_eq!(pim("3 مليار 200 متر"), Some(3000.0), "an area after the milliard is not part of the price");
        assert_eq!(pim("السعر 1.2 مليار
2غرف + غرفة صلاة"), Some(1200.0), "the next line is not part of the price");
        assert!(pim("3 غرف كريدي حوالي 0550 000 000 السعر 150 مليون").is_some_and(|v| v == 150.0), "a phone is not a number with thousands");
        let p = parse("السعر 50000 للمترا كامل 360 مليون", None).unwrap();
        assert_eq!((p.price_in_million, p.price_per_meter), (Some(360.0), Some(50000.0)));
        assert_eq!(ppm("ارض 436م السعر عطاو 38300دج"), Some(38300.0));
        assert_eq!(pim("ارض 436م السعر عطاو 38300دج"), None);
        assert_eq!(pim("قطعة 500 م2 للبيع"), None, "an area in م2 is not a price");
        assert_eq!(pim("دوبل فصاد على شارع 2م و3م، الأرض 240 متر، السعر 510 مليون."), Some(510.0));
        assert_eq!(pim("طالب 24000 للمترا عقد بوتكي فصاد 6 م"), None);
        assert_eq!(pim("نجار داود طالب 18000 للمتر | السعر: 250 م"), Some(250.0));
    }

    #[test]
    fn unitless_shorthand_confirmed_rules() {
        assert_eq!(pim("منزل 220م طالب 12"), Some(1200.0));
        assert_eq!(pim("منزل 220م عقد مسجل طالب 12 مع الوسيط 0550000000"), Some(1200.0), "a word starting with م is not the metre unit");
        assert_eq!(pim("منزل 165م عطاو 12 طالب 15 يقبل المبادلة"), Some(1500.0));
        assert_eq!(pim("منزل 107م طالب 1.3"), Some(1300.0));
        assert_eq!(pim("ارض 110م العقد مسجل طالب 220"), Some(220.0));
        assert_eq!(ppm("ارض 500م خلف مركز التدبر طالب 15500"), Some(15500.0));
        assert_eq!(ppm("ارض 800م طالب 27"), Some(27.0));
        assert_eq!(parse("800 م
سعر 27
800 م ارض", None).unwrap().price_per_meter, Some(27.0), "a line break is not a thousands separator");
        assert_eq!(pim("منزل 412م طالب 2750"), Some(2750.0));
        assert_eq!(ppm("ارض 850م طالب 2500"), Some(2500.0));
        let p = parse("منزل 220م طالب 12", None).unwrap();
        assert_eq!((p.reading, p.plausible), ("shorthand", Some(true)));
    }

    #[test]
    fn implausible_and_non_prices() {
        // 9 مليار for a 20 m² shop is 4.5 M DA per m²: flagged
        let p = parse("محل 20م طالب 9", None).unwrap();
        assert_eq!(p.plausible, Some(false));
        assert!(p.confidence < 0.6);
        assert_eq!(parse("منزل فيه طالب 3 غرف", None), None);
        assert_eq!(parse("شقة F3 للكراء", None), None);
    }

    #[test]
    fn a_rent_period_is_not_a_sale_price() {
        assert_eq!(parse("غراج 35م السعر 12000 على 3اشهر 35", None), None);
        assert_eq!(parse("منزل 120م السعر 6000000 على 6 اشهر", None), None);
    }
}
