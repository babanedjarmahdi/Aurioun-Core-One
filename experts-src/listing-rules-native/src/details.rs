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
    Details { rooms, floors, basement: r.basement.is_match(&t), built_area_m2, currency, ambiguous }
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

#[cfg(test)]
mod tests {
    use super::*;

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
