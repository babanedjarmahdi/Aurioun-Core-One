//! Text normalisation and language identification shared by the understanding layer.

/// Lower-case, fold Arabic letter variants, map Arabic-Indic digits, drop diacritics and
/// tatweel, collapse whitespace. Matches the normaliser the listing Experts were trained with.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = true;
    for c in text.chars() {
        let mapped = match c {
            '\u{0640}' => continue, // tatweel
            '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06ED}' => continue,
            '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap(),
            '۰'..='۹' => char::from_digit(c as u32 - '۰' as u32, 10).unwrap(),
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ى' | 'ئ' => 'ي',
            'ة' => 'ه',
            'ؤ' => 'و',
            c => c,
        };
        if mapped.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
            continue;
        }
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
        last_space = false;
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Words of a normalised text (letters and digits; everything else separates).
pub fn words(normalized: &str) -> Vec<&str> {
    normalized
        .split(|c: char| !(c.is_alphanumeric() || c == '+' || c == '\''))
        .filter(|w| !w.is_empty())
        .collect()
}

/// True if `needle` (normalised, may contain spaces) occurs in `hay` on word boundaries.
pub fn contains_phrase(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let is_word = |c: char| c.is_alphanumeric();
    let mut start = 0;
    while let Some(pos) = hay[start..].find(needle) {
        let at = start + pos;
        let end = at + needle.len();
        let before_ok = hay[..at].chars().next_back().map_or(true, |c| !is_word(c));
        let after_ok = hay[end..].chars().next().map_or(true, |c| !is_word(c));
        if before_ok && after_ok {
            return true;
        }
        start = at + needle.chars().next().map_or(1, |c| c.len_utf8());
    }
    false
}

const FRENCH: &[&str] = &[
    "le", "la", "les", "de", "des", "du", "un", "une", "et", "est", "pour", "avec", "dans", "sur", "à",
    "vendre", "louer", "combien", "quel", "quelle", "je", "vous",
];
const ENGLISH: &[&str] = &[
    "the", "a", "an", "and", "is", "for", "with", "in", "on", "of", "to", "what", "how", "sale", "rent",
    "remember", "can", "you", "i",
];

/// Coarse language identification: "ar", "fr", "en", "mixed" or "unknown".
pub fn detect_language(text: &str) -> &'static str {
    let (mut arabic, mut latin) = (0usize, 0usize);
    for c in text.chars() {
        match c {
            '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' => arabic += 1,
            'a'..='z' | 'A'..='Z' | 'À'..='ÿ' => latin += 1,
            _ => {}
        }
    }
    let letters = arabic + latin;
    if letters == 0 {
        return "unknown";
    }
    let ar_share = arabic as f64 / letters as f64;
    if ar_share >= 0.8 {
        return "ar";
    }
    let norm = normalize(text);
    let ws = words(&norm);
    let fr = ws.iter().filter(|w| FRENCH.contains(w)).count()
        + norm.chars().filter(|c| "éèêàçùôî".contains(*c)).count();
    let en = ws.iter().filter(|w| ENGLISH.contains(w)).count();
    let latin_lang = if fr > en { "fr" } else if en > fr { "en" } else { "unknown" };
    if ar_share >= 0.2 {
        "mixed"
    } else {
        latin_lang
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_matches_training_normaliser() {
        assert_eq!(normalize("أرضٌ  إلى  آخر"), "ارض الي اخر");
        assert_eq!(normalize("شقّة"), "شقه");
        assert_eq!(normalize("مســـاحة ١٢٣ م"), "مساحه 123 م");
        assert_eq!(normalize("  VILLA  R+1 "), "villa r+1");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn phrase_matching_respects_word_boundaries() {
        assert!(contains_phrase("شقه للكراء", "شقه"));
        assert!(contains_phrase("a louer f3", "a louer"));
        assert!(!contains_phrase("اداره الشركه", "دار"));
        assert!(!contains_phrase("", "x"));
        assert!(contains_phrase("دار دار", "دار"));
    }

    #[test]
    fn language_detection() {
        assert_eq!(detect_language("فيلا للبيع في وهران"), "ar");
        assert_eq!(detect_language("Appartement à louer avec balcon"), "fr");
        assert_eq!(detect_language("what is the price of the house"), "en");
        assert_eq!(detect_language("12 + 4"), "unknown");
        assert_eq!(detect_language("شقة F3 للكراء appartement"), "mixed");
    }
}
