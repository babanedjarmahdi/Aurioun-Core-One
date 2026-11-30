//! 2.4.0: what a listing says about the building, beyond type, area and price.
//!
//! - `rooms`: every "N غرف" counted ("طابق ارضي 2 غرف ... طابق اول 2 غرف" = 4); without
//!   one, an "F3" gives 3.
//! - `floors`: levels from the ground up ("وسط الدار" / "طابق ارضي" = ground, "طابق اول" /
//!   "اتاج1" = first, "R+2" = three); `basement` for "لكاف" / "اكاف" (dug below ground, not a
//!   floor).
//! - `built_area_m2`: "المبني 117م", "بواطي 80م", "90 مبني": the built part, so `area_m2`
//!   stays the land.
//! - `currency`: a price in euros or dollars is not read as centimes; it is reported, and
//!   the DA price fields stay empty.
//! - `ambiguous`: fields the text gives in more than one way (several plots "250/500/1000",
//!   two asking prices), so a person checks them instead of trusting one. Nothing is guessed.

use crate::normalize_arabic_letters;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub rooms: Option<u32>,
    pub floors: Option<u32>,
    pub basement: bool,
    pub built_area_m2: Option<f64>,
    pub currency: &'static str,
    pub ambiguous: Vec<&'static str>,
    /// 2.5.0: where `area_m2` came from, "text" (the description) or "title".
    pub area_source: Option<&'static str>,
    /// 2.6.0: the owner sells to buy, or accepts an exchange, and what for.
    pub deal: Option<Deal>,
}

/// A deal beyond a plain sale, with what the owner wants read like a listing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Deal {
    pub text: DealText,
    /// The type wanted, in the lexicon's words ("منزل", "أرض"...), when the clause names one.
    pub wants_type: Option<&'static str>,
    pub wants_area_m2: Option<f64>,
    /// A place the clause names, as the place table knows it (the CRM resolves it on its map).
    pub wants_place: Option<String>,
}

struct Res {
    rooms: Regex,
    f_number: Regex,
    ground: Regex,
    first: Regex,
    second: Regex,
    third: Regex,
    r_plus: Regex,
    two_floors: Regex,
    n_floors: Regex,
    basement: Regex,
    built_before: Regex,
    built_after: Regex,
    euro: Regex,
    dollar: Regex,
    several_plots: Regex,
    area: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| {
        let b = |p: &str| Regex::new(&format!("(?i){p}")).unwrap();
        Res {
            rooms: b(r"(\d+)\s*(?:غرف|غرفه|غرفات|chambres?|pi[eè]ces?|rooms?)"),
            f_number: b(r"(?:^|[^\p{L}\p{N}])f\s*([1-9])(?:[^\p{L}\p{N}]|$)"),
            ground: b(r"طابق\s*(?:ال)?ارضي|الطابق\s*الارضي|وسط\s*(?:ال)?دار|ري[ضد]\s*شوصي|rez|rdc"),
            first: b(r"طابق\s*(?:ال)?او[و]?[لا]+|الطابق\s*الاول|ا?تاج\s*(?:1|الاول)|1er\s*[ée]tage"),
            second: b(r"طابق\s*(?:ال)?ثاني|ا?تاج\s*2|2[eè]me\s*[ée]tage"),
            third: b(r"طابق\s*(?:ال)?ثالث|ا?تاج\s*3"),
            r_plus: b(r"r\s*\+\s*([1-9])"),
            two_floors: b(r"طابقين"),
            n_floors: b(r"(\d)\s*طوابق"),
            basement: b(r"(?:^|[^\p{L}])(?:ل?ا?كاف|أكاف|cave|sous[- ]sol)(?:[^\p{L}]|$)"),
            built_before: b(r"(?:المبني|مبني|مبنيه|المساحه\s*المبنيه|مساحه\s*البناء|بواطي|باطي)\s*(?:حوالي|حولي)?\s*(\d+(?:\.\d+)?)"),
            built_after: b(r"(\d+(?:\.\d+)?)\s*م?\s*(?:مبني|مبنيه|بنيان)(?:[^\p{L}]|$)"),
            euro: b(r"اورو|يورو|euros?|€"),
            dollar: b(r"دولار|dollars?|\$|usd"),
            several_plots: b(r"\d+\s*/\s*\d+\s*/\s*\d+|قطعتين|\d+\s*قطع|اراضي\s*حسب\s*الطلب|مختلف\s*المساحات"),
            area: b(r"(\d+(?:\.\d+)?)\s*(?:م²|م2|متر\s*مربع|متر|م)(?:[^\p{L}\p{N}]|$)"),
        }
    })
}

/// The details of one listing. `text` is the description as written.
pub fn read(text: &str) -> Details {
    let r = res();
    let t = normalize_arabic_letters(&crate::to_west(text));
    let rooms_sum: u32 = r.rooms.captures_iter(&t).filter_map(|c| c[1].parse::<u32>().ok()).filter(|n| *n > 0 && *n < 40).sum();
    let rooms = if rooms_sum > 0 { Some(rooms_sum.min(60)) } else { r.f_number.captures(&t).and_then(|c| c[1].parse().ok()) };

    let mut level: Option<u32> = None; // highest level above ground (0 = ground floor)
    let mut see = |l: u32| level = Some(level.map_or(l, |x| x.max(l)));
    if r.ground.is_match(&t) {
        see(0);
    }
    if r.first.is_match(&t) {
        see(1);
    }
    if r.second.is_match(&t) {
        see(2);
    }
    if r.third.is_match(&t) {
        see(3);
    }
    if let Some(n) = r.r_plus.captures(&t).and_then(|c| c[1].parse::<u32>().ok()) {
        see(n);
    }
    if r.two_floors.is_match(&t) {
        see(1);
    }
    if let Some(n) = r.n_floors.captures(&t).and_then(|c| c[1].parse::<u32>().ok()).filter(|n| (1..=9).contains(n)) {
        see(n - 1);
    }
    let floors = level.map(|l| l + 1);

    let built_area_m2 = r.built_before.captures(&t).or_else(|| r.built_after.captures(&t))
        .and_then(|c| c[1].parse::<f64>().ok()).filter(|v| *v >= 10.0 && *v < 100_000.0);

    let currency = if r.euro.is_match(&t) { "EUR" } else if r.dollar.is_match(&t) { "USD" } else { "DZD" };
    let mut ambiguous = Vec::new();
    if r.several_plots.is_match(&t) {
        ambiguous.push("area");
    }
    if currency != "DZD" {
        ambiguous.push("price");
    }
    Details { rooms, floors, basement: r.basement.is_match(&t), built_area_m2, currency, ambiguous, area_source: None, deal: None }
}

/// The land area when the area first read is the built one: the first other area in the
/// text (not a street or a frontage), or None.
pub fn land_area(text: &str, area: Option<f64>, built: Option<f64>) -> Option<f64> {
    let (Some(a), Some(b)) = (area, built) else { return area };
    if (a - b).abs() > 1e-9 {
        return area;
    }
    let t = normalize_arabic_letters(&crate::to_west(text));
    res().area.captures_iter(&t).filter_map(|c| {
        let m = c.get(1)?;
        // a street, a frontage or a width is not an area
        let before: String = t[..m.start()].chars().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
        if ["فصاد", "عرض", "شارع", "طريق", "واجهه", "عمق"].iter().any(|w| before.contains(w)) {
            return None;
        }
        m.as_str().parse::<f64>().ok()
    }).find(|v| *v >= 20.0 && (*v - b).abs() > 1e-9)
}

/// The area a listing's title gives (a Google Earth placemark is usually named "180م"),
/// used only when the description has none. Measured on the 504 real titles (2026-11-25):
/// 403 are "N م", 26 are hectares, 25 say "رقم" and 23 are a bare number; the last two are
/// lot numbers, not areas, so a title counts only with a unit and never with "رقم".
/// Several different areas ("2000/3000/5000") give no area and `true` (ambiguous).
pub fn title_area(title: &str) -> (Option<f64>, bool) {
    static R: OnceLock<(Regex, Regex, Regex)> = OnceLock::new();
    let (area, hectare, lot) = R.get_or_init(|| {
        (
            // "180م", "300 م", "م2000", "120 متر", "250m"
            // a digit may follow the unit: "150م120م" is two areas written together
            Regex::new(r"(?i)(\d+(?:\.\d+)?)\s*(?:م²|م2|متر|م|m²|m2|m)(?:[^\p{L}]|$)|(?:^|[^\p{L}\p{N}])م\s*(\d+(?:\.\d+)?)").unwrap(),
            // "2 هكتار ونص", "1 هكتار و 600 م", "3 ه و 5000 م", "5هكتار"
            Regex::new(r"(\d+(?:\.\d+)?)\s*(?:هكتار|هكتارات|اهكتار|اهكتارات|ه)(?:[^\p{L}\p{N}]|$)\s*(?:و\s*(نص|نصف)|و\s*(\d+)\s*(?:م|متر))?").unwrap(),
            Regex::new(r"رقم").unwrap(),
        )
    });
    let t = normalize_arabic_letters(&crate::to_west(title));
    if lot.is_match(&t) {
        return (None, false);
    }
    if let Some(c) = hectare.captures(&t) {
        let ha: f64 = c[1].parse().unwrap_or(0.0);
        let half = if c.get(2).is_some() { 5_000.0 } else { 0.0 };
        let extra: f64 = c.get(3).and_then(|m| m.as_str().parse().ok()).unwrap_or(0.0);
        let v = ha * 10_000.0 + half + extra;
        return if v > 0.0 { (Some(v), false) } else { (None, false) };
    }
    let mut values: Vec<f64> = area.captures_iter(&t)
        .filter_map(|c| c.get(1).or(c.get(2)).and_then(|m| m.as_str().parse::<f64>().ok()))
        .filter(|v| *v >= 10.0 && *v < 1_000_000.0)
        .collect();
    // "2000/3000/5000": the unit is written once for several plots
    let slashed = Regex::new(r"\d+\s*/\s*\d+").unwrap().is_match(&t);
    if slashed {
        values.extend(Regex::new(r"\d+(?:\.\d+)?").unwrap().find_iter(&t).filter_map(|m| m.as_str().parse::<f64>().ok()).filter(|v| *v >= 10.0));
    }
    values.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let distinct: Vec<f64> = values.iter().fold(Vec::new(), |mut acc, v| {
        if !acc.iter().any(|x: &f64| (x - v).abs() < 1e-9) {
            acc.push(*v);
        }
        acc
    });
    // "250 ...500 م": other numbers beside the areas make it a list of plots
    let all_numbers = Regex::new(r"\d+(?:\.\d+)?").unwrap().find_iter(&t)
        .filter_map(|m| m.as_str().parse::<f64>().ok()).filter(|v| *v >= 10.0)
        .filter(|v| !distinct.iter().any(|x| (x - v).abs() < 1e-9)).count();
    if all_numbers > 0 && !t.contains("بات") {
        return (None, !distinct.is_empty());
    }
    match distinct.as_slice() {
        [] => (None, false),
        [one] => (Some(*one), false),
        // "150م120م باتي": a land area then a built one; the first is the land
        [first, ..] if !slashed && t.contains("بات") => (Some(*first), false),
        _ => (None, true),
    }
}

/// Is the area `value` in this description a part of the property rather than the property?
/// Measured on RE-Gold (2026-11-25), where a title gave the true area: the number read
/// from the description was the part a deed covers ("عقد بوتكي 200م الباقي عرفي", "عقد 90م
/// بوتكي"), a frontage or a street ("فصاد 10 م", "6 امتار على 28 م"), a building on land
/// ("منزل تقليدي 50م", "لكاف محفورة 80م"), a neighbour's ("عندو 65 م") or a price
/// ("طالب 250م"). On land, a building's area is a part; on a house it is the house.
pub fn is_part_area(text: &str, value: f64, land: bool) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let area = R.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)\s*(?:م²|م2|متر|امتار|م)(?:[^\p{L}]|$)").unwrap());
    let t = normalize_arabic_letters(&crate::to_west(text));
    let mut seen = false;
    for c in area.captures_iter(&t) {
        let m = c.get(1).unwrap();
        if m.as_str().parse::<f64>().map_or(true, |v| (v - value).abs() > 1e-9) {
            continue;
        }
        seen = true;
        let before: String = t[..m.start()].chars().rev().take(18).collect::<Vec<_>>().into_iter().rev().collect();
        let after: String = t[c.get(0).unwrap().end()..].chars().take(14).collect();
        let word_before = |ws: &[&str]| ws.iter().any(|w| before.contains(w));
        let part = word_before(&["فصاد", "عرض", "شارع", "طريق", "واجهه", "عمق", " على", "عندو", "الجار", "طالب", "سعر", "عطاو"])
            || word_before(&["عقد", "بوتكي", "بوتيكي", "مسجل", "كارني"]) && !before.contains("مساحه")
            || ["الباقي", "باقي", "بوتكي", "بوتيكي", "ابوتيكي", "مسجل", "عقد", "فصاد"].iter().any(|w| after.trim_start().starts_with(w))
            || land && word_before(&["منزل", "دار", "بيت", "غرفه", "مسكن", "ستوديو", "لكاف", "اكاف", "بنيان", "محل"]);
        if !part {
            return false; // at least one mention states it as the property's area
        }
    }
    seen
}

/// 2.6.0: what the owner wants in return. Measured on the 73 real listings that mention it
/// (2026-11-25): "يقبل المبادلة بمنزل فيني", "امكانية المبادلة مع ارض الشواهين", "مبادلة بمنزل
/// وزيادة 200 مليون", "بيع او مبادلة", "يبحث عن مبادلة في التوزوز", "ليس له زيادة مال".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DealText {
    /// "exchange" (only an exchange), "sell_or_exchange" (a price or a sale is also stated),
    /// "sell_to_buy" (sells in order to buy something).
    pub intent: &'static str,
    /// The clause after the exchange or buy words: what the owner wants.
    pub wants_text: Option<String>,
    /// A vehicle is accepted in exchange ("مبادلة بي سيارة").
    pub wants_vehicle: bool,
    /// Money added in the exchange ("وزيادة 200 مليون" = 200), and who pays is not said.
    pub top_up_million: Option<f64>,
    /// "وزيادة مال", "مع الزيادة": a top-up without an amount.
    pub top_up_mentioned: bool,
    /// "ليس له زيادة مال", "راس راس": an exchange without money.
    pub top_up_none: bool,
}

/// The deal a listing offers beyond a plain sale, or None for a plain sale.
pub fn deal(text: &str) -> Option<DealText> {
    static R: OnceLock<[Regex; 6]> = OnceLock::new();
    let [exchange, buy, sale, top_up, no_top_up, vehicle] = R.get_or_init(|| {
        [
            Regex::new(r"(?:يقبل\s*(?:ال)?|امكانيه\s*(?:ال)?|اماكنيه\s*(?:ال)?|ممكنت?\s*(?:ال)?|مدبيه\s*|احوس\s*على\s*|يبحث\s*عن\s*|طلب\s*|للمبادله|او\s*)?(?:مبادله|مبادلات|تبادل)").unwrap(),
            Regex::new(r"يبيع\s*(?:باش|و|ل)\s*يشري|حاب\s*يشري|يحب\s*يشري|باش\s*يشري|يبيع\s*و\s*يشري|يشري\s*بدال").unwrap(),
            Regex::new(r"طالب|السعر|سعر|للبيع|بيع\s*او|البيع\s*او|يبيع|عطاو|مليون|مليار|للمتر").unwrap(),
            Regex::new(r"(?:زياده|يزيد|و\s*زياده)\s*(?:حوالي\s*)?(\d+(?:\.\d+)?)(?:\s*(?:الي|الى|-)\s*(\d+(?:\.\d+)?))?\s*(?:مليون|ملاين|م(?:[^\p{L}\d]|$))").unwrap(),
            Regex::new(r"ليس\s*له\s*زياده|بدون\s*زياده|راس\s*راس|بلا\s*زياده").unwrap(),
            Regex::new(r"^(?:\s*(?:ب|بي|مع|ب\s*ال)\s*)?سياره|(?:او|و)\s*سياره").unwrap(),
        ]
    });
    let t = normalize_arabic_letters(&crate::to_west(text));
    let (intent, m) = if let Some(m) = buy.find(&t) {
        ("sell_to_buy", m)
    } else if let Some(m) = exchange.find(&t) {
        let sale_too = sale.is_match(&t);
        (if sale_too { "sell_or_exchange" } else { "exchange" }, m)
    } else {
        return None;
    };
    // the clause after the words, to the end of its line or field
    let rest = &t[m.end()..];
    let end = rest.find(['\n', '/', '|']).unwrap_or(rest.len());
    let clause = rest[..end].trim().trim_start_matches(|c: char| c == ':' || c == '،' || c == ',').trim();
    // The CRM keeps a card on one line, so the clause also ends where the next field starts:
    // a top-up, a price, the deed, a phone number, a name or a viewing note; 8 words at most.
    static STOP: OnceLock<Regex> = OnceLock::new();
    let stop = STOP.get_or_init(|| {
        Regex::new(r"\s(?:و\s*)?زياده|\s(?:و\s*)?يزيد|\s(?:ال)?سعر|\sطالب|\sاخر\s*كلام|\sعطاو|\s(?:ال)?عقد|\sرقم|\sمتوفر|\sللمعاينه|\sالمتابعه|\sمدبيه|\sالحاج|\sالشيخ|\sمع\s+[^\sمبا]|\d[\d .]{6,}|\sممكن").unwrap()
    });
    let clause = match stop.find(&format!(" {clause}")) {
        Some(m) => clause[..m.start().saturating_sub(1).min(clause.len())].trim(),
        None => clause,
    };
    let clause: String = clause.split_whitespace().take(8).collect::<Vec<_>>().join(" ");
    let wants_text = clause.chars().any(char::is_alphabetic).then_some(clause);
    // "زيادة 80 الى 100 مليون للمبادلة": the top-up may come just before the words (20 characters)
    let from = t[..m.start()].char_indices().rev().nth(19).map_or(0, |(i, _)| i);
    let around = &t[from..];
    let money = top_up.captures(around).or_else(|| top_up.captures(&t));
    let top_up_million = money.as_ref().and_then(|c| c.get(2).or(c.get(1))).and_then(|v| v.as_str().parse::<f64>().ok());
    let top_up_none = no_top_up.is_match(&t);
    let top_up_mentioned = !top_up_none && (top_up_million.is_some() || Regex::new(r"زياده\s*(?:مال|دراهم)|مع\s*(?:ال)?زياده|و\s*مال|زياده$").unwrap().is_match(&t));
    let wants_vehicle = wants_text.as_deref().is_some_and(|w| vehicle.is_match(w));
    Some(DealText { intent, wants_text, wants_vehicle, top_up_million, top_up_mentioned, top_up_none })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portions_follow_the_text_not_a_window() {
        // The requirement's own sentence: 40 customary + 39 registered, one property.
        let p = portions("ارض 40م عرفي 39 مسجل فلاحي فيها الفوراج");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], Portion { area_m2: Some(40.0), contract: Some("عرفي"), documentation: "customary" });
        assert_eq!(p[1], Portion { area_m2: Some(39.0), contract: Some("مسجل"), documentation: "documented" });
    }

    #[test]
    fn a_unit_less_area_before_the_deed_counts() {
        let p = portions("ارض 40م عرفي 39 مسجل");
        assert_eq!(p.iter().map(|x| x.area_m2).collect::<Vec<_>>(), vec![Some(40.0), Some(39.0)]);
    }

    #[test]
    fn a_single_undivided_property_has_no_portions() {
        assert!(portions("منزل 120م عقد مسجل").is_empty());
        assert!(portions("ارض 300م طالب 14 للمتر").is_empty());
    }

    #[test]
    fn two_deeds_without_a_split_keep_the_ambiguity() {
        let p = portions("أرض 79م بعقدين");
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|x| x.area_m2.is_none() && x.contract.is_none()));
    }

    #[test]
    fn a_named_remainder_is_its_own_portion() {
        let p = portions("عقد بوتكي 200م والباقي عرفي");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].contract, Some("عقد بوتكي"));
        assert_eq!(p[1].contract, Some("عرفي"));
        assert_eq!(p[1].area_m2, None);
    }

    #[test]
    fn several_areas_without_a_deed_stay_unpaired() {
        let p = portions("أرض بجزأين 50م و30م");
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|x| x.contract.is_none() && x.documentation == "unknown"));
    }

    #[test]
    fn deals_from_real_wording() {
        let d = deal("منزل 90م / طالب 350 مليون / مبادلة مع منزل و زيادة 100 مليون").unwrap();
        assert_eq!((d.intent, d.top_up_million, d.top_up_mentioned), ("sell_or_exchange", Some(100.0), true));
        assert_eq!(d.wants_text.as_deref(), Some("مع منزل"));
        // one-line cards: the clause stops at the phone, the price or the deed
        assert_eq!(deal("يقبل المبادلة بمنزل في شواهين قرب مسجد الاغتنام 0562511692").unwrap().wants_text.as_deref(), Some("بمنزل في شواهين قرب مسجد الاغتنام"));
        assert_eq!(deal("مبادلة بمنزل و مال سعر 2200 للمتر اخر كلام 1900").unwrap().wants_text.as_deref(), Some("بمنزل و مال"));
        assert_eq!(deal("مبادلة 200 بباز 05.42.23.59.14").unwrap().wants_text.as_deref(), Some("200 بباز"));
        assert_eq!(deal("يقبل المبادلة 0661234567").unwrap().wants_text, None);
        let d = deal("يقبل المبادلة بمنزل فيني").unwrap();
        assert_eq!((d.intent, d.wants_text.as_deref()), ("exchange", Some("بمنزل فيني")));
        assert!(deal("طلب مبادلة بمنزل فيني ليس له زيادة مال").unwrap().top_up_none);
        assert!(deal("سعر طالب 200 مليون يقبل مبادلة بي سيارة").unwrap().wants_vehicle);
        assert!(!deal("يقبل المبادلة مع ارض كبيرة سيارة تصل").unwrap().wants_vehicle);
        assert_eq!(deal("زيادة 80 الى 100 مليون للمبادلة بمنزل اكبر").unwrap().top_up_million, Some(100.0));
        assert_eq!(deal("يبيع باش يشري منزل في بوهراوة").unwrap().intent, "sell_to_buy");
        // an area that may grow is not a deal
        assert_eq!(deal("ارض 278م ممكن الزيادة الى 500م"), None);
        assert_eq!(deal("ارض 200م طالب 25000 للمتر"), None);
    }

    #[test]
    fn part_areas() {
        assert!(is_part_area("العقد بوتكي 200م الباقي عرفي", 200.0, true));
        assert!(is_part_area("فصاد 10 م / بوتيكي", 10.0, true));
        assert!(is_part_area("ارض محوطة +منزل تقليدي 50م طابق ارضي", 50.0, true));
        assert!(is_part_area("طالب 250م / الزعبي", 250.0, false));
        assert!(!is_part_area("منزل 107م سومي فيني", 107.0, false));
        assert!(!is_part_area("ارض 150م ناحية التوزوز", 150.0, true));
        assert!(!is_part_area("ارض 300م / عقد مسجل بمساحة 300م", 300.0, true));
    }

    #[test]
    fn title_areas() {
        assert_eq!(title_area("180م"), (Some(180.0), false));
        assert_eq!(title_area("300 م++++++"), (Some(300.0), false));
        assert_eq!(title_area("م2000"), (Some(2000.0), false));
        assert_eq!(title_area("25م للكراء"), (Some(25.0), false));
        assert_eq!(title_area("2 هكتار ونص"), (Some(25_000.0), false));
        assert_eq!(title_area("1 هكتار و 600 م"), (Some(10_600.0), false));
        assert_eq!(title_area("5هكتار"), (Some(50_000.0), false));
        assert_eq!(title_area("2 اهكتار"), (Some(20_000.0), false));
        assert_eq!(title_area("50م/50م"), (Some(50.0), false));
        assert_eq!(title_area("- 150م120م باتي"), (Some(150.0), false));
        // lot numbers and bare numbers are not areas; several plots are ambiguous
        assert_eq!(title_area("رقم 236"), (None, false));
        assert_eq!(title_area("42رقم"), (None, false));
        assert_eq!(title_area("295"), (None, false));
        assert_eq!(title_area("2000/3000/5000"), (None, true));
        assert_eq!(title_area("250 ...500 م++++"), (None, true));
        assert_eq!(title_area("واد نشوا"), (None, false));
    }

    #[test]
    fn rooms_floors_basement() {
        let d = read("منزل ناحية باباسعد م221 / المبني 117م / عقد دفتر عقاري / لكاف + وسط الدار + طابق اول +13 غرفة + سطح");
        assert_eq!((d.rooms, d.floors, d.basement, d.built_area_m2), (Some(13), Some(2), true, Some(117.0)));
        let d = read("لكاف 2 غرف + وسط لكاف\nطابق ارضي 2 غرف + دورة مياه\nطابق الاوال 2 غرف + دورة مياه");
        assert_eq!((d.rooms, d.floors, d.basement), (Some(6), Some(2), true));
        assert_eq!(read("فيلا R+2 للبيع").floors, Some(3));
        assert_eq!(read("شقة F3 للبيع").rooms, Some(3));
        assert_eq!(read("منزل فيني طابق واحد").floors, None);
        assert_eq!(read("ارض 200م محوطة").rooms, None);
    }

    #[test]
    fn built_area_and_land() {
        assert_eq!(read("كركاس سومي فيني افونسي / 120م بواطي 80م").built_area_m2, Some(80.0));
        assert_eq!(read("400م / 90 مبني / محوطة").built_area_m2, Some(90.0));
        // the first area read was the built one: the land is the other area
        let t = "منزل باباسعد / المبني 117م / المساحة 221م";
        assert_eq!(land_area(t, Some(117.0), Some(117.0)), Some(221.0));
        assert_eq!(land_area("المبني 117م / فصاد 8م", Some(117.0), Some(117.0)), None);
        assert_eq!(land_area(t, Some(221.0), Some(117.0)), Some(221.0));
    }

    #[test]
    fn currency_and_ambiguity() {
        let d = read("5قطع اراضي فلاحية في اسبانيا / سعر 170 الف اورو جملة");
        assert_eq!(d.currency, "EUR");
        assert!(d.ambiguous.contains(&"price") && d.ambiguous.contains(&"area"));
        assert!(read("3 اراضي محوطة 250/500/1000م").ambiguous.contains(&"area"));
        assert_eq!(read("ارض 300م طالب 25000").ambiguous, Vec::<&str>::new());
    }
}

/// One contractual portion named in a listing: an area and the deed that covers
/// it. `documentation` is the coarse class the UI groups by; `contract` is the
/// deed as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Portion {
    pub area_m2: Option<f64>,
    pub contract: Option<&'static str>,
    pub documentation: &'static str,
}

/// Deed words, longest first, with the documentation class each implies.
const DEEDS: &[(&str, &str)] = &[
    ("دفتر عقاري", "documented"),
    ("محفظه عقاريه", "documented"),
    ("عقد مسجل", "documented"),
    ("عقد مشهر", "documented"),
    ("عقد بوتكي", "documented"),
    ("عقد بوتيكي", "documented"),
    ("بوتكي", "documented"),
    ("بوتيكي", "documented"),
    ("مسجل", "documented"),
    ("مشهر", "documented"),
    ("عقد عرفي", "customary"),
    ("عرفي", "customary"),
    ("عرفيه", "customary"),
    ("حيازه", "unverified"),
    ("استفاده", "unverified"),
];

/// The portions a listing names, in the order the text names them.
///
/// Two things this deliberately does not do: it does not pair an area with a deed
/// the text does not put beside it, and it does not subtract a named part from a
/// total to invent the remainder. A listing that says "أرض 79م بعقدين" has two
/// portions and no way to know which deed covers which part, so it yields two
/// portions with no contract rather than a guess.
pub fn portions(text: &str) -> Vec<Portion> {
    static AREA: OnceLock<Regex> = OnceLock::new();
    let area = AREA.get_or_init(|| {
        Regex::new(r"(\d{2,5}(?:[.,]\d+)?)\s*(?:م²|م2|متر مربع|متر|م(?:[^\p{L}\d]|$))").unwrap()
    });
    let t = crate::normalize_arabic_letters(text);

    // Every area and every deed word, with where it sits, so pairing follows the
    // text's order and adjacency rather than a loose window that can reach across
    // another deed ("40م عرفي 39 مسجل" must never pair 40 with مسجل).
    let mut areas: Vec<(usize, usize, f64)> = area
        .captures_iter(&t)
        .filter_map(|c| {
            let v: f64 = c.get(1)?.as_str().replace(',', ".").parse().ok()?;
            let m = c.get(0)?;
            (v >= 10.0).then_some((m.start(), m.end(), v))
        })
        .collect();
    areas.sort_by_key(|a| a.0);

    let mut deeds: Vec<(usize, usize, &'static str, &'static str)> = Vec::new();
    for (word, class) in DEEDS {
        let mut from = 0usize;
        while let Some(pos) = t[from..].find(word) {
            let s = from + pos;
            let e = s + word.len();
            deeds.push((s, e, *word, *class));
            from = e;
        }
    }
    deeds.sort_by_key(|d| (d.0, usize::MAX - d.1));
    let mut accepted: Vec<(usize, usize, &'static str, &'static str)> = Vec::new();
    for d in deeds {
        if accepted.iter().any(|a| d.0 < a.1 && a.0 < d.1) {
            continue; // "عقد مسجل" wins over the "مسجل" inside it
        }
        accepted.push(d);
    }
    accepted.sort_by_key(|d| d.0);

    let mut out: Vec<Portion> = Vec::new();
    let mut used_areas = vec![false; areas.len()];
    let mut used_deeds = vec![false; accepted.len()];

    // Adjacent pairs, in text order. An area and a deed belong together only when
    // at most a short gap separates them and no other token sits in between.
    let mut i = 0usize;
    while i < areas.len() {
        if used_areas[i] {
            i += 1;
            continue;
        }
        let (_a_start, a_end, a_val) = areas[i];
        let next = accepted
            .iter()
            .enumerate()
            .filter(|(j, _)| !used_deeds[*j])
            .find(|(_, d)| d.0 >= a_end && d.0 - a_end <= 12);
        if let Some((j, d)) = next {
            used_areas[i] = true;
            used_deeds[j] = true;
            out.push(Portion { area_m2: Some(a_val), contract: Some(d.2), documentation: d.3 });
        }
        i += 1;
    }
    // Deed first: "عقد بوتكي 200م".
    for j in 0..accepted.len() {
        if used_deeds[j] {
            continue;
        }
        let d = accepted[j];
        let next = areas
            .iter()
            .enumerate()
            .filter(|(k, _)| !used_areas[*k])
            .find(|(_, a)| a.0 >= d.1 && a.0 - d.1 <= 12);
        if let Some((k, a)) = next {
            used_areas[k] = true;
            used_deeds[j] = true;
            out.push(Portion { area_m2: Some(a.2), contract: Some(d.2), documentation: d.3 });
            continue;
        }
        // "39 مسجل": the area may be written without its unit, right before the deed.
        static BACK: OnceLock<Regex> = OnceLock::new();
        let back = BACK.get_or_init(|| Regex::new(r"(\d{2,5})[\s،,.]*$").unwrap());
        if let Some(c) = back.captures(&t[..d.0]) {
            let start = c.get(1).unwrap().start();
            let v: f64 = c[1].parse().unwrap_or(0.0);
            let already = areas
                .iter()
                .enumerate()
                .any(|(k, a)| used_areas[k] && a.0 == start);
            if v >= 10.0 && !already {
                used_deeds[j] = true;
                out.push(Portion { area_m2: Some(v), contract: Some(d.2), documentation: d.3 });
            }
        }
    }
    out.sort_by_key(|p| {
        p.area_m2
            .and_then(|v| areas.iter().find(|a| a.2 == v).map(|a| a.0))
            .unwrap_or(usize::MAX)
    });

    // "الباقي عرفي": a remainder whose size the text does not give.
    if out.len() == 1 {
        static REST: OnceLock<Regex> = OnceLock::new();
        let rest = REST.get_or_init(|| Regex::new(r"(?:الباقي|باقي)\s*(?:عقد\s*)?(\S+)").unwrap());
        if let Some(c) = rest.captures(&t) {
            let word = crate::normalize_arabic_letters(&c[1]);
            if let Some((w, class)) = DEEDS.iter().find(|(d, _)| word.starts_with(d)) {
                out.push(Portion { area_m2: None, contract: Some(*w), documentation: class });
            }
        }
    }

    if !out.is_empty() {
        // One area with one deed is the whole property, not a portion of it.
        if out.len() == 1 && out[0].area_m2.is_some() {
            return Vec::new();
        }
        return out;
    }

    // "بعقدين" names two deeds and no split: two portions, no invented areas.
    static TWO: OnceLock<Regex> = OnceLock::new();
    let two = TWO.get_or_init(|| Regex::new(r"(?:عقدين|عقدان|زوج عقود|2\s*عقد|عقد 2)").unwrap());
    if two.is_match(&t) {
        return vec![
            Portion { area_m2: None, contract: None, documentation: "unknown" },
            Portion { area_m2: None, contract: None, documentation: "unknown" },
        ];
    }
    // More than one area and no deed beside any of them: parts, with the ambiguity kept.
    if areas.len() >= 2 {
        return areas
            .into_iter()
            .map(|(_, _, v)| Portion { area_m2: Some(v), contract: None, documentation: "unknown" })
            .collect();
    }
    Vec::new()
}
