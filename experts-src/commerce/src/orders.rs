//! Order lists against a limited stock: "classify these messages as orders, the iPhone 15
//! has only 3 left; once they are gone the remaining orders are out of stock".
//!
//! Reading the quantities is language work; giving out the stock is arithmetic. So the
//! rules here read each order's quantity (digits, number words in Arabic / Darija /
//! French / English, Arabic duals such as "هاتفين"), the Core allocates the stock exactly,
//! first come first served, and a language model, when one is installed, reads every
//! quantity a second time. Where the two readings differ the order is reported as a
//! conflict instead of silently trusting either.

use acp::text;
use serde_json::{json, Value};

/// Words that open an order: "الطلب 1", "طلب 2", "order 3", "commande 4".
const ORDER_MARKERS: &[&str] = &["الطلبيه", "طلبيه", "الطلب", "طلب", "order", "commande", "request"];
/// Words that say the following number is what is left in stock.
const STOCK_WORDS: &[&str] = &[
    "كميه", "الكميه", "مخزون", "المخزون", "متبقي", "متبقيه", "باقي", "بقي", "بقات", "بقاو", "بقا", "متوفر", "المتوفر", "متوفره",
    "ستوك", "الستوك", "stock", "remaining", "left", "available", "reste", "restant", "restants", "disponible", "disponibles",
    "dispo", "quantity", "quantite", "quantité",
];
/// Brands written in Arabic letters: a number right after one is a model ("ايفون 15").
const BRANDS: &[&str] = &["ايفون", "ايفونات", "سامسونج", "سامسونغ", "شاومي", "ريدمي", "هواوي", "اوبو", "نوكيا", "جالاكسي", "غالاكسي", "بيكسل", "اوبوو"];
/// Nouns for a unit of the product; with the dual ending "ين" they mean two.
const UNIT_NOUNS: &[&str] = &[
    "هاتف", "تلفون", "تليفون", "جهاز", "ايفون", "بورطابل", "قطعه", "حبه", "علبه", "كرتون", "كرطون", "كرطونه", "قاروره", "كيس", "باكيه",
];
/// After "ربع", these make it a quarter ("ربع كيلو"), not the Darija four ("ربع تلفونات").
const QUARTER_OF: &[&str] = &["كيلو", "كلغ", "كغ", "لتر", "ساعه", "متر", "ساعة"];
/// Words that are not a customer's name at the start of an order.
const NOT_NAMES: &[&str] = &[
    "اريد", "نريد", "نحب", "حاب", "بغيت", "نبغي", "احجز", "السلام", "من", "سجل", "اطلب", "ابغي", "عندي", "هل", "ممكن", "لو", "مرحبا",
    "i", "we", "please", "hello", "hi", "je", "nous", "bonjour", "salut", "svp",
];

/// A number written as a word (normalised text: ة is ه). Darija forms included: ربعة,
/// ثمنية, the teens حداش…تسعطاش, the tens ربعين…, ميا.
fn number_word(w: &str) -> Option<u32> {
    Some(match w {
        "واحد" | "واحده" | "وحده" | "one" | "un" | "une" | "single" | "seule" => 1,
        "اثنين" | "اثنان" | "اثنتين" | "زوج" | "جوج" | "زوز" | "two" | "deux" | "pair" | "paire" => 2,
        "ثلاثه" | "ثلاث" | "تلاته" | "تلات" | "تلت" | "three" | "trois" => 3,
        "اربعه" | "اربع" | "ربعه" | "ربع" | "four" | "quatre" => 4,
        "خمسه" | "خمس" | "five" | "cinq" => 5,
        "سته" | "ست" | "six" => 6,
        "سبعه" | "سبع" | "seven" | "sept" => 7,
        "ثمانيه" | "ثمان" | "ثمنيه" | "تمنيه" | "ثماني" | "eight" | "huit" => 8,
        "تسعه" | "تسع" | "nine" | "neuf" => 9,
        "عشره" | "عشر" | "ten" | "dix" => 10,
        "حداش" | "احداش" | "eleven" | "onze" => 11,
        "طناش" | "اثناش" | "twelve" | "douze" | "dozen" | "douzaine" => 12,
        "ثلطاش" | "تلطاش" | "thirteen" | "treize" => 13,
        "ربعطاش" | "اربعطاش" | "fourteen" | "quatorze" => 14,
        "خمسطاش" | "fifteen" | "quinze" => 15,
        "سطاش" | "sixteen" | "seize" => 16,
        "سبعطاش" | "seventeen" => 17,
        "ثمنطاش" | "تمنطاش" | "eighteen" => 18,
        "تسعطاش" | "nineteen" => 19,
        "عشرين" | "عشرون" | "twenty" | "vingt" => 20,
        "ثلاثين" | "تلاتين" | "ثلاثون" | "thirty" | "trente" => 30,
        "ربعين" | "اربعين" | "اربعون" | "forty" | "quarante" => 40,
        "خمسين" | "خمسون" | "fifty" | "cinquante" => 50,
        "ميا" | "ميه" | "مائه" | "مئه" | "hundred" | "cent" => 100,
        _ => return None,
    })
}

/// The count written at word `i`, looking one word ahead where the next word changes it:
/// "une douzaine" / "a dozen" = 12, "ربع كيلو" = a quarter (not a count).
fn count_at(words: &[&str], i: usize) -> Option<u32> {
    let next = words.get(i + 1).copied().unwrap_or("");
    match words[i] {
        "un" | "une" | "a" if ["douzaine", "dozen"].contains(&next) => return Some(12),
        "a" => return None,
        "ربع" if QUARTER_OF.contains(&next) => return None,
        _ => {}
    }
    number_word(words[i])
}

/// "هاتفين" / "تلفونين" = 2, and the feminine dual "علبتين" / "قارورتين" (ة becomes ت).
fn is_dual(w: &str) -> bool {
    let Some(stem) = w.strip_suffix("ين") else { return false };
    UNIT_NOUNS.contains(&stem) || stem.strip_suffix('ت').is_some_and(|s| UNIT_NOUNS.contains(&format!("{s}ه").as_str()))
}

#[derive(Debug, Clone)]
pub struct Order {
    pub index: usize,
    pub label: String,
    pub customer: Option<String>,
    pub text: String,
    pub quantity: Option<u32>,
    /// What the quantity was read from: a digit, a number word, an Arabic dual, or nothing
    /// written (one unit assumed).
    pub cue: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct OrderList {
    pub instructions: String,
    pub stock: Option<u32>,
    pub orders: Vec<Order>,
}

fn is_number(w: &str) -> Option<u32> {
    (!w.is_empty() && w.chars().all(|c| c.is_ascii_digit())).then(|| w.parse().ok()).flatten()
}

/// Product names written in Latin letters (normalised to lower case).
const LATIN_PRODUCTS: &[&str] = &[
    "iphone", "ipad", "galaxy", "samsung", "redmi", "xiaomi", "huawei", "oppo", "nokia", "pixel", "note", "macbook",
    "playstation", "ps", "xbox", "honor", "realme", "infinix", "tecno", "vivo", "poco", "pro", "max", "plus", "ultra",
];

/// A number that names a model rather than a count: right after a product or brand name
/// ("iPhone 15", "ايفون 15", "Galaxy 24"). "wants 3" or "il reste 3" stay counts.
fn is_model_number(words: &[&str], i: usize) -> bool {
    i > 0 && (LATIN_PRODUCTS.contains(&words[i - 1]) || BRANDS.contains(&words[i - 1]))
}

/// Split the text at order markers followed by a number. Positions are in `normalized`
/// words, so splitting works the same on "الطلب 1", "الطلب ١" and "Order #1".
fn split_orders(original: &str) -> Option<(String, Vec<(String, String)>)> {
    // Work on whitespace tokens of the original text so the order text keeps its spelling.
    let toks: Vec<&str> = original.split_whitespace().collect();
    let norm: Vec<String> = toks.iter().map(|t| text::normalize(t.trim_matches(|c: char| !c.is_alphanumeric()))).collect();
    let mut starts = Vec::new();
    for i in 0..toks.len() {
        // "عندي طلبية: 3 حبات" / "Order: 3 units" — a marker that ends with ":" introduces
        // the order's content, it does not number it.
        if !ORDER_MARKERS.contains(&norm[i].as_str()) || toks[i].ends_with(':') {
            continue;
        }
        let num = norm.get(i + 1).map(|n| n.trim_start_matches('#').to_string());
        if num.as_deref().and_then(is_number).is_some() {
            starts.push(i);
        }
    }
    if starts.len() < 2 {
        return None;
    }
    let pre = toks[..starts[0]].join(" ");
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(toks.len());
        let label = format!("{} {}", toks[s], toks[s + 1]);
        let body = toks[s + 2..end].join(" ");
        out.push((label, body.trim_start_matches(['—', '–', '-', ':', '،', ',', '.']).trim().to_string()));
    }
    Some((pre, out))
}

/// Read the stock from the instructions: a count (not a model number) next to a stock word.
fn read_stock(instructions: &str) -> Option<u32> {
    let n = text::normalize(instructions);
    let words = text::words(&n);
    if !words.iter().any(|w| STOCK_WORDS.contains(w)) {
        return None;
    }
    let counts: Vec<u32> = words
        .iter()
        .enumerate()
        .filter(|(i, _)| !is_model_number(&words, *i))
        .filter_map(|(_, w)| is_number(w))
        .collect();
    match counts.as_slice() {
        [one] => Some(*one),
        _ => {
            // Several numbers: the one closest after a stock word.
            let pos = words.iter().position(|w| STOCK_WORDS.contains(w))?;
            words.iter().enumerate().skip(pos).find(|(i, w)| !is_model_number(&words, *i) && is_number(w).is_some()).and_then(|(_, w)| is_number(w))
        }
    }
}

/// The quantity one order asks for, and what it was read from.
pub fn read_quantity(order: &str) -> (Option<u32>, &'static str) {
    let n = text::normalize(order);
    let words = text::words(&n);
    for (i, w) in words.iter().enumerate() {
        if let Some(q) = is_number(w) {
            if !is_model_number(&words, i) && q > 0 && q < 10_000 {
                return (Some(q), "digit");
            }
        }
        if let Some(q) = count_at(&words, i) {
            return (Some(q), "word");
        }
        if is_dual(w) {
            return (Some(2), "dual");
        }
    }
    let product = words.iter().any(|w| {
        UNIT_NOUNS.iter().any(|u| w.starts_with(u)) || BRANDS.contains(w) || ["هواتف", "تلفونات", "phone", "phones", "iphone", "telephone", "téléphone"].contains(w)
    });
    if product {
        (Some(1), "assumed")
    } else {
        (None, "none")
    }
}

/// Every count written in an order (digits that are not model numbers, number words, 2 for
/// a dual) and every model number ("iPhone 15" -> 15).
fn written_numbers(order: &str) -> (Vec<u32>, Vec<u32>) {
    let n = text::normalize(order);
    let words = text::words(&n);
    let (mut counts, mut models) = (Vec::new(), Vec::new());
    for (i, w) in words.iter().enumerate() {
        if let Some(q) = is_number(w) {
            if is_model_number(&words, i) { models.push(q) } else { counts.push(q) }
        } else if let Some(q) = count_at(&words, i) {
            counts.push(q);
        } else if is_dual(w) {
            counts.push(2);
        }
    }
    (counts, models)
}

/// How a second reader's quantity compares with the rules' reading of the same order:
/// - `agree`: the same number;
/// - `rejected`: not a possible reading of this text: no number in the reply, a model
///   number ("15" from "iPhone 15"), or a count written nowhere in the order (1 excepted:
///   it is what a single item without a number means);
/// - `disagree`: a possible but different reading (e.g. 1 for "هاتفين").
pub fn judge_reading(order: &str, rules: Option<u32>, reading: Option<u32>) -> &'static str {
    let Some(m) = reading else { return "rejected" };
    if Some(m) == rules {
        return "agree";
    }
    let (counts, models) = written_numbers(order);
    if (models.contains(&m) && !counts.contains(&m)) || (m != 1 && !counts.contains(&m)) {
        return "rejected";
    }
    "disagree"
}

fn customer(order: &str) -> Option<String> {
    let first = order.split_whitespace().next()?.trim_matches(|c: char| !c.is_alphanumeric());
    let n = text::normalize(first);
    (!first.is_empty() && !NOT_NAMES.contains(&n.as_str()) && number_word(&n).is_none() && is_number(&n).is_none() && !is_dual(&n))
        .then(|| first.to_string())
}

/// An order list, when the text has at least two numbered orders.
pub fn parse(original: &str) -> Option<OrderList> {
    let (instructions, parts) = split_orders(original)?;
    let orders = parts
        .into_iter()
        .enumerate()
        .map(|(i, (label, body))| {
            let (quantity, cue) = read_quantity(&body);
            Order { index: i + 1, label, customer: customer(&body), text: body, quantity, cue: cue.to_string() }
        })
        .collect();
    Some(OrderList { stock: read_stock(&instructions), instructions, orders })
}

#[allow(dead_code)]
pub fn looks_like_orders(original: &str) -> bool {
    split_orders(original).is_some()
}

/// Give out the stock first come, first served. An order larger than what is left is not
/// served (`insufficient`) and later smaller orders may still be; once nothing is left the
/// rest are `out_of_stock`.
pub fn allocate(list: &OrderList, quantities: &[Option<u32>]) -> (Vec<Value>, Value) {
    let mut left = list.stock;
    let mut rows = Vec::new();
    let (mut accepted, mut allocated) = (0u32, 0u32);
    for (o, q) in list.orders.iter().zip(quantities) {
        let (status, given) = match (q, left) {
            (None, _) => ("unknown_quantity", 0),
            (Some(_), None) => ("requested", 0),
            (Some(q), Some(l)) if *q <= l => {
                left = Some(l - q);
                accepted += 1;
                allocated += q;
                ("accepted", *q)
            }
            (Some(_), Some(0)) => ("out_of_stock", 0),
            (Some(_), Some(_)) => ("insufficient", 0),
        };
        rows.push(json!({"index": o.index, "label": o.label, "customer": o.customer, "text": o.text,
                         "quantity": q, "allocated": given, "status": status, "remaining_after": left}));
    }
    let summary = json!({"stock": list.stock, "accepted_orders": accepted, "allocated": allocated, "remaining": left,
                         "not_served": rows.iter().filter(|r| r["status"] != "accepted").count()});
    (rows, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = "قم بتصنيف الرسائل التالية الى طالبات للمنتجات مع تحديد الكمية المطلوبة علما ان كمية هاتف ايفون 15 هي 3 فقط متبقية لذا بعد اكتمال العدد صنف الطلبات المتبقية على ان المخزون نفذ الطلب 1 — أحمد أريد هاتفين iPhone 15، إذا متوفرين أرسل لي تأكيد الطلب. الطلب 2 — سمير السلام عليكم، احجز لي آيفون 15 واحد، نحتاجه اليوم. الطلب 3 — خالد نحب نشري زوج تلفونات iPhone 15، هل ما زالوا موجودين؟ الطلب 4 — يوسف أريد 3 هواتف iPhone 15، هل يمكن توفيرها؟ الطلب 5 — محمد من فضلك سجل لي هاتف iPhone 15 واحد، وسأدفع عند الاستلام.";

    #[test]
    fn the_iphone_example() {
        let l = parse(EXAMPLE).expect("orders");
        assert_eq!(l.stock, Some(3));
        let q: Vec<Option<u32>> = l.orders.iter().map(|o| o.quantity).collect();
        assert_eq!(q, vec![Some(2), Some(1), Some(2), Some(3), Some(1)]);
        let names: Vec<String> = l.orders.iter().map(|o| o.customer.clone().unwrap_or_default()).collect();
        assert_eq!(names, vec!["أحمد", "سمير", "خالد", "يوسف", "محمد"]);
        let (rows, sum) = allocate(&l, &q);
        let st: Vec<&str> = rows.iter().map(|r| r["status"].as_str().unwrap()).collect();
        assert_eq!(st, vec!["accepted", "accepted", "out_of_stock", "out_of_stock", "out_of_stock"]);
        assert_eq!(sum["allocated"], 3);
        assert_eq!(sum["remaining"], 0);
    }

    #[test]
    fn insufficient_then_smaller_order_served() {
        let l = parse("stock left: 4 units. Order 1 Ali wants 3 phones. Order 2 Sara wants two. Order 3 Omar wants one.").unwrap();
        assert_eq!(l.stock, Some(4));
        let q: Vec<Option<u32>> = l.orders.iter().map(|o| o.quantity).collect();
        let (rows, _) = allocate(&l, &q);
        let st: Vec<&str> = rows.iter().map(|r| r["status"].as_str().unwrap()).collect();
        assert_eq!(st, vec!["accepted", "insufficient", "accepted"]);
    }

    #[test]
    fn quantities() {
        assert_eq!(read_quantity("نحب جوج تلفونات"), (Some(2), "word"));
        assert_eq!(read_quantity("بغيت هاتفين"), (Some(2), "dual"));
        assert_eq!(read_quantity("احجز لي آيفون 15"), (Some(1), "assumed"));
        assert_eq!(read_quantity("je veux 4 iPhone 15"), (Some(4), "digit"));
        assert_eq!(read_quantity("أريد ٣ هواتف"), (Some(3), "digit"));
        assert_eq!(read_quantity("merci"), (None, "none"));
    }

    #[test]
    fn second_readings_are_judged() {
        let ahmed = "أحمد أريد هاتفين iPhone 15، إذا متوفرين أرسل لي تأكيد الطلب.";
        let khalid = "خالد نحب نشري زوج تلفونات iPhone 15، هل ما زالوا موجودين؟";
        assert_eq!(judge_reading(ahmed, Some(2), Some(2)), "agree");
        assert_eq!(judge_reading(ahmed, Some(2), Some(1)), "disagree", "1 is a possible (wrong) reading of a dual");
        assert_eq!(judge_reading(khalid, Some(2), Some(15)), "rejected", "15 is the model number");
        assert_eq!(judge_reading(khalid, Some(2), Some(10)), "rejected", "10 is written nowhere");
        assert_eq!(judge_reading(khalid, Some(2), None), "rejected");
        assert_eq!(judge_reading("Ali wants 3 or 4 phones", Some(3), Some(4)), "disagree");
    }

    #[test]
    fn darija_numbers_duals_and_quarters() {
        assert_eq!(read_quantity("بغيت ربعة كراطن"), (Some(4), "word"));
        assert_eq!(read_quantity("حاب نشري ربع تلفونات"), (Some(4), "word"));
        assert_eq!(read_quantity("عطيني ربع كيلو و زوج حبات"), (Some(2), "word"), "ربع كيلو is a quarter");
        assert_eq!(read_quantity("حاب ثمنية"), (Some(8), "word"));
        assert_eq!(read_quantity("جيبلي طناش حبة"), (Some(12), "word"));
        assert_eq!(read_quantity("ديرلي خمسطاش حبة"), (Some(15), "word"));
        assert_eq!(read_quantity("نريد عشرين قطعة"), (Some(20), "word"));
        assert_eq!(read_quantity("Send me a dozen boxes"), (Some(12), "word"));
        assert_eq!(read_quantity("une douzaine de boîtes"), (Some(12), "word"));
        assert_eq!(read_quantity("أريد علبتين"), (Some(2), "dual"));
        assert_eq!(read_quantity("جيبلي قارورتين"), (Some(2), "dual"));
    }

    #[test]
    fn stock_in_darija_and_colon_labels() {
        let l = parse("عندنا غير 5 تلفونات Redmi Note 13 في الستوك. الطلب 1 — نسيم نحب زوج. الطلب 2 — أمين بغيت ثلاثة.").unwrap();
        assert_eq!(l.stock, Some(5));
        let l = parse("بقاو 10 حبات برك. الطلب 1 — سليم حاب ربعة. الطلب 2 — هشام حاب ستة.").unwrap();
        assert_eq!(l.stock, Some(10));
        let l = parse("Order 1 — عندي طلبية: 3 حبات Redmi Note 13\nOrder 2 — merci").unwrap();
        assert_eq!(l.orders.len(), 2);
        assert_eq!(l.orders[0].quantity, Some(3));
    }

    #[test]
    fn a_listing_is_not_an_order_list() {
        assert!(!looks_like_orders("Appartement F3 à louer centre ville 80m2 acte notarié"));
        assert!(!looks_like_orders("فيلا للبيع في وهران 300م"));
    }
}
