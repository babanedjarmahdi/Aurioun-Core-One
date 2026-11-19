//! Dates as people say them: "غدوة", "بعد غدوة", "الخميس الجاي", "dans 3 jours",
//! "next friday", "12/11/2026", "على 10" / "à 10h30". Resolved against a reference date
//! (the machine's local date unless `now` is given), so appointments and follow-ups get a
//! real calendar date.

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

/// Days since 1970-01-01 (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

/// 0 = Monday … 6 = Sunday.
pub fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

const WEEKDAY_NAMES: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// The machine's local date.
pub fn today() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            rest: [u16; 4],
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
        }
        let mut t = SystemTime { year: 0, month: 0, dow: 0, day: 0, rest: [0; 4] };
        // SAFETY: valid, correctly sized SYSTEMTIME.
        unsafe { GetLocalTime(&mut t) };
        days_from_civil(t.year as i64, t.month as i64, t.day as i64)
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        (secs / 86400) as i64
    }
}

fn iso(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_iso(s: &str) -> Option<i64> {
    let p: Vec<i64> = s.split('-').filter_map(|x| x.parse().ok()).collect();
    (p.len() == 3).then(|| days_from_civil(p[0], p[1], p[2]))
}

fn norm(text: &str) -> String {
    acp::text::normalize(text)
}

/// Weekday index (0 = Monday) for a normalised word in Arabic, Darija, French or English.
fn weekday_word(w: &str) -> Option<i64> {
    let w = w.trim_start_matches("ال").trim_start_matches('ل');
    Some(match w {
        "اثنين" | "اتنين" | "ثنين" | "تنين" | "lundi" | "monday" => 0,
        "ثلاثاء" | "ثلاثا" | "تلاتاء" | "تلاتا" | "ثلاث" | "mardi" | "tuesday" => 1,
        "اربعاء" | "اربعا" | "ربعا" | "mercredi" | "wednesday" => 2,
        "خميس" | "jeudi" | "thursday" => 3,
        "جمعه" | "vendredi" | "friday" => 4,
        "سبت" | "samedi" | "saturday" => 5,
        "احد" | "حد" | "dimanche" | "sunday" => 6,
        _ => return None,
    })
}

/// Resolve the first date expression in `text`. `now` is an ISO date (default: today).
pub fn resolve(text: &str, now: Option<&str>) -> Value {
    let base = now.and_then(parse_iso).unwrap_or_else(today);
    let t = norm(text);
    static RES: OnceLock<[Regex; 5]> = OnceLock::new();
    let [explicit, after_n, ago_n, time, iso_re] = RES.get_or_init(|| {
        [
            Regex::new(r"\b(\d{1,2})[/.-](\d{1,2})(?:[/.-](\d{2,4}))?\b").unwrap(),
            Regex::new(r"(?:بعد|في|خلال|dans|in|d'ici)\s*(\d+|يومين|جمعتين|سمانتين|شهرين)\s*(يوم|ايام|يام|jours?|days?|سمانه|سمانات|اسبوع|اسابيع|جمعه|semaines?|weeks?|شهر|اشهر|شهور|mois|months?)?").unwrap(),
            Regex::new(r"(?:قبل|il y a)\s*(\d+)\s*(يوم|ايام|jours?|اسبوع|semaines?|شهر|mois)|(\d+)\s*(days?|weeks?|months?)\s*ago").unwrap(),
            Regex::new(r"(?:\bعلي|\bمع|\ba|\bà|\bat)\s*(?:الساعه\s*)?(\d{1,2})(?:[:h.](\d{2}))?\s*(?:h\b|heures?|o'clock|الصباح|الصبح|العشيه|المساء|pm|am)?").unwrap(),
            Regex::new(r"\b(\d{4})-(\d{2})-(\d{2})\b").unwrap(),
        ]
    });
    let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w)) || list.iter().any(|p| p.contains(' ') && t.contains(p));
    let mut found: Option<(i64, &str, String)> = None;
    if let Some(c) = iso_re.captures(&t) {
        found = Some((days_from_civil(c[1].parse().unwrap(), c[2].parse().unwrap(), c[3].parse().unwrap()), "explicit", c[0].to_string()));
    } else if let Some(c) = explicit.captures(&t).filter(|c| c[2].parse::<i64>().is_ok_and(|m| (1..=12).contains(&m))) {
        let (y0, _, _) = civil_from_days(base);
        let y = c.get(3).map_or(y0, |y| {
            let v: i64 = y.as_str().parse().unwrap();
            if v < 100 { 2000 + v } else { v }
        });
        found = Some((days_from_civil(y, c[2].parse().unwrap(), c[1].parse().unwrap()), "explicit", c[0].to_string()));
    } else if has(&["بعد غدوه", "بعد غدا", "après-demain", "apres-demain", "day after tomorrow"]) {
        found = Some((base + 2, "relative", "after tomorrow".into()));
    } else if let Some(c) = after_n.captures(&t) {
        let n: i64 = match &c[1] {
            "يومين" => 2,
            "جمعتين" | "سمانتين" => 14,
            "شهرين" => 60,
            d => d.parse().unwrap_or(0),
        };
        let unit = c.get(2).map_or("", |m| m.as_str());
        let k = if ["سمانه", "سمانات", "اسبوع", "اسابيع", "جمعه", "semaine", "semaines", "week", "weeks"].contains(&unit) {
            7
        } else if ["شهر", "اشهر", "شهور", "mois", "month", "months"].contains(&unit) {
            30
        } else {
            1
        };
        let n = if ["جمعتين", "سمانتين", "شهرين"].contains(&&c[1]) { n } else { n * k };
        if n > 0 {
            found = Some((base + n, "relative", c[0].to_string()));
        }
    }
    if found.is_none() {
        if let Some(c) = ago_n.captures(&t) {
            let (n, unit) = match (c.get(1), c.get(3)) {
                (Some(n), _) => (n.as_str(), c.get(2).map_or("", |m| m.as_str())),
                (_, Some(n)) => (n.as_str(), c.get(4).map_or("", |m| m.as_str())),
                _ => ("0", ""),
            };
            let k = if unit.starts_with("اسبوع") || unit.starts_with("semaine") || unit.starts_with("week") { 7 } else if unit.starts_with("شهر") || unit == "mois" || unit.starts_with("month") { 30 } else { 1 };
            found = Some((base - n.parse::<i64>().unwrap_or(0) * k, "relative", c[0].to_string()));
        } else if has(&["غدوه", "غدا", "demain", "tomorrow"]) {
            found = Some((base + 1, "relative", "tomorrow".into()));
        } else if has(&["البارح", "امس", "البارحه", "hier", "yesterday"]) {
            found = Some((base - 1, "relative", "yesterday".into()));
        } else if has(&["اليوم", "ليوم", "aujourd'hui", "today", "tonight", "ce soir"]) {
            found = Some((base, "relative", "today".into()));
        } else if let Some((i, wd)) = words.iter().enumerate().find_map(|(i, w)| weekday_word(w).map(|d| (i, d))) {
            let next_week = words.get(i + 1).is_some_and(|w| ["الجايه", "الجاي", "القادم", "القادمه", "prochain", "prochaine"].contains(w))
                || (i > 0 && words[i - 1] == "next");
            let mut delta = (wd - weekday(base)).rem_euclid(7);
            if delta == 0 {
                delta = 7;
            }
            let _ = next_week; // "الخميس" and "الخميس الجاي" both mean the coming Thursday
            found = Some((base + delta, "weekday", words[i].to_string()));
        }
    }
    let time = time.captures(&t).and_then(|c| {
        let h: i64 = c[1].parse().ok()?;
        let m: i64 = c.get(2).map_or(Some(0), |m| m.as_str().parse().ok())?;
        let pm = c[0].contains("العشيه") || c[0].contains("المساء") || c[0].contains("pm");
        let h = if pm && h < 12 { h + 12 } else { h };
        (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
    });
    match found {
        Some((d, kind, expr)) => json!({"date": iso(d), "weekday": WEEKDAY_NAMES[weekday(d) as usize], "time": time,
                                        "kind": kind, "expression": expr, "reference": iso(base)}),
        None => json!({"date": null, "time": time, "kind": "none", "reference": iso(base), "abstain": true}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: Option<&str> = Some("2026-11-19"); // a Thursday

    fn date(t: &str) -> String {
        resolve(t, NOW)["date"].as_str().unwrap_or("none").to_string()
    }

    #[test]
    fn calendar_math() {
        let d = days_from_civil(2026, 11, 19);
        assert_eq!(civil_from_days(d), (2026, 11, 19));
        assert_eq!(WEEKDAY_NAMES[weekday(d) as usize], "thursday");
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 28) + 1), (2024, 2, 29));
    }

    #[test]
    fn spoken_dates() {
        assert_eq!(date("نتلاقاو غدوة على 10"), "2026-11-20");
        assert_eq!(resolve("نتلاقاو غدوة على 10", NOW)["time"], "10:00");
        assert_eq!(date("بعد غدوة"), "2026-11-21");
        assert_eq!(date("الموعد الخميس الجاي"), "2026-11-26");
        assert_eq!(date("rendez-vous samedi à 14h30"), "2026-11-21");
        assert_eq!(resolve("rendez-vous samedi à 14h30", NOW)["time"], "14:30");
        assert_eq!(date("dans 3 jours"), "2026-11-22");
        assert_eq!(date("بعد 2 سمانات"), "2026-12-03");
        assert_eq!(date("in 10 days"), "2026-11-29");
        assert_eq!(date("il y a 2 jours"), "2026-11-17");
        assert_eq!(date("البارح"), "2026-11-18");
        assert_eq!(date("signature le 05/12/2026"), "2026-12-05");
        assert_eq!(date("next monday"), "2026-11-23");
        assert_eq!(date("الاحد"), "2026-11-22");
        assert_eq!(resolve("شحال الساعة؟", NOW)["date"], Value::Null);
    }
}
