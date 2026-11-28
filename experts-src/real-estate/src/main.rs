//! real-estate: domain knowledge that does not belong in the Core or in a generic tool.
//!
//! - listing.price    Algerian asking prices, including the agency's unitless shorthand
//!                    (price.rs); routed like a listing Expert, reconciled with them
//! - property.search  someone looking for a property: what they want (listing Experts,
//!                    through the Core) and the related notes in memory (core.recall)
//! - listing.read     the local language model with the agency LoRA reads the listing
//!                    (text.generate, then json.validate); a third reader next to the rules
//!                    and the classifier. Only fields written the same way as the other
//!                    readers are put to the vote (type, price, price per m², phone); deed,
//!                    status, location and area go under "detail" (different label sets in
//!                    the training data; area is weak, 0.37 on validation).

// One price reader for the whole system: listing-rules' price.rs, under the agency's price
// words (lexicon, model/prices.json). 1.1.0: listing.price no longer votes next to
// listing-rules (it would be the same code agreeing with itself); its reading, plausibility
// and the other stated prices go under "detail".
use listing_rules::price;
use listing_rules::Rules;
use std::sync::OnceLock;

/// The rule engine with the agency vocabulary from this version's model folder, if installed.
fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| {
        let dir = std::env::var_os("AURIOUN_MODEL_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| "model".into());
        let read = |f: &str| std::fs::read_to_string(dir.join(f));
        match (read("property-types.json"), read("prices.json")) {
            (Ok(t), Ok(p)) => Rules::new().with_lexicon(&t, &p).unwrap_or_default(),
            _ => Rules::new(),
        }
    })
}

/// Exactly the prompt the adapter was trained with (training/build_lora_data.py).
const FIELDS: [&str; 8] = ["property_type", "status", "deed_type", "location", "area_m2", "price_in_million", "price_per_meter", "phone"];
fn listing_prompt(text: &str) -> String {
    format!("Extract the real-estate listing fields as JSON with exactly these keys: {}. price_in_million is the total in million centimes (1 مليار = 1000), price_per_meter is the price per m² as written. Use null for anything the text does not say.

Listing:
{}", FIELDS.join(", "), text.trim())
}
const ADAPTER: &str = "terraflow-agency";

fn adapter_installed() -> bool {
    std::env::var("AURIOUN_MODEL_STATE").ok().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["adapters"].as_array().is_some_and(|a| a.iter().any(|x| x["id"] == ADAPTER)))
}

fn model_read_with(text: &str, installed: bool, mut call: impl FnMut(&str, Value) -> Result) -> Value {
    let empty = |why: String| json!({"detail": {"label": null, "note": why}});
    let abstained = |why: String| json!({"abstain": true, "detail": {"label": null, "note": why}});
    if !installed {
        return empty("the agency adapter is not installed on the active model".into());
    }
    let gen = call("text.generate", json!({"prompt": listing_prompt(text), "max_tokens": 200, "temperature": 0.0, "adapter": ADAPTER}));
    let g = match gen {
        Ok(g) => g,
        Err(e) => return abstained(format!("language model: {}", e.message)),
    };
    let schema = json!({"type": "object", "required": FIELDS});
    let checked = call("json.validate", json!({"text": g["text"], "schema": schema}));
    let c = match checked {
        Ok(c) => c,
        Err(e) => return abstained(format!("json.validate: {}", e.message)),
    };
    if c["valid"] != true {
        return abstained(format!("model output is not valid: {}", c["errors"]));
    }
    let v = &c["value"];
    let num = |k: &str| v[k].as_f64().map(|x| json!(x)).unwrap_or(Value::Null);
    json!({
        "property_type": v["property_type"].as_str().map(|t| json!({"label": t, "confidence": 0.7})).unwrap_or(Value::Null),
        "price_in_million": num("price_in_million"),
        "price_per_meter": num("price_per_meter"),
        "phone": v["phone"].as_str().map(|p| json!(p.chars().filter(|c| c.is_ascii_digit()).collect::<String>())).unwrap_or(Value::Null),
        "confidence": 0.7,
        "detail": {"label": null, "deed_type": v["deed_type"], "status": v["status"], "location": v["location"], "area_m2": v["area_m2"],
                   "model": g["model"], "tokens_per_s": g["tokens_per_s"], "repairs": c["repairs"]}
    })
}

fn listing_read_with(input: &Value, installed: bool, mut call: impl FnMut(&str, Value) -> Result) -> Result {
    let texts = input
        .get("texts")
        .and_then(Value::as_array)
        .filter(|a| a.len() <= 256 && a.iter().all(Value::is_string))
        .ok_or_else(|| acp::Error { code: "INVALID_INPUT", message: "'texts' must be an array of at most 256 strings".into() })?;
    let readings: Vec<Value> = texts.iter().map(|t| model_read_with(t.as_str().unwrap_or(""), installed, &mut call)).collect();
    let mut out = json!({"readings": readings});
    if !readings.is_empty() && readings.iter().all(|r| r.get("abstain") == Some(&Value::Bool(true))) {
        out["abstain"] = json!(true);
    }
    Ok(out)
}

use acp::{str_field, Component, Core, Result};
use serde_json::{json, Value};

/// Fields a person may correct, and what each may hold.
const FEEDBACK_FIELDS: [&str; 7] = ["property_type", "deed_type", "status", "area_m2", "price_in_million", "price_per_meter", "location"];

fn bounded_opt_str<'a>(obj: &'a Value, key: &str, max_chars: usize) -> std::result::Result<Option<&'a str>, acp::Error> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() || t.chars().count() > max_chars {
                return Err(acp::Error { code: "INVALID_INPUT", message: format!("'{key}' must be 1 to {max_chars} characters") });
            }
            Ok(Some(t))
        }
        _ => Err(acp::Error { code: "INVALID_INPUT", message: format!("'{key}' must be a string") }),
    }
}

/// 1.2.0 `listing.feedback`: a person's correction of what the readers found in a listing
/// (a conflict they settled, or a field they changed before saving). Appended to
/// `<expert_data>/feedback.jsonl` (falling back to `<data>/feedback.jsonl`), preserving the
/// JSONL record shape (`at`, `source`, `text`, `corrections`).
fn feedback(input: &Value) -> Result {
    feedback_with_grant(input, &acp::Grant::from_env())
}

fn feedback_with_grant(input: &Value, grant: &acp::Grant) -> Result {
    let bad = |m: &str| Err(acp::Error { code: "INVALID_INPUT", message: m.into() });
    if !input.is_object() {
        return bad("input must be an object");
    }
    let text = input.get("text").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if text.is_empty() || text.chars().count() > 5000 {
        return bad("'text' must be a listing of 1 to 5000 characters");
    }
    let source = bounded_opt_str(input, "source", 200)?.unwrap_or("unknown");
    let note = bounded_opt_str(input, "note", 1000)?;
    let Some(corrections) = input.get("corrections").and_then(Value::as_array).filter(|c| !c.is_empty() && c.len() <= 20) else {
        return bad("'corrections' must be an array of 1 to 20 items");
    };
    for c in corrections {
        if !c.is_object() {
            return bad("each correction must be an object");
        }
        let field = c.get("field").and_then(Value::as_str).unwrap_or("");
        if !FEEDBACK_FIELDS.contains(&field) {
            return bad(&format!("unknown field '{field}'; one of {}", FEEDBACK_FIELDS.join(", ")));
        }
        match c.get("chosen") {
            Some(Value::String(s)) if s.chars().count() <= 500 => {}
            Some(Value::String(_)) => return bad("'chosen' string must be at most 500 characters"),
            Some(Value::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => {}
            Some(Value::Null) => {}
            _ => return bad("'chosen' must be a string, a finite number or null"),
        }
        bounded_opt_str(c, "reason", 1000)?;
        bounded_opt_str(c, "note", 1000)?;
        if let Some(opts) = c.get("options").filter(|v| !v.is_null()) {
            let Some(arr) = opts.as_array() else {
                return bad("'options' must be an array");
            };
            if arr.len() > 20 {
                return bad("'options' must have at most 20 items");
            }
        }
        if serde_json::to_string(c).map_or(true, |s| s.len() > 8192) {
            return bad("correction entry exceeds maximum size");
        }
    }
    let dir = grant.expert_data_dir().ok_or(acp::Error { code: "NOT_READY", message: "no data folder granted".into() })?;
    std::fs::create_dir_all(&dir).map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    let path = dir.join("feedback.jsonl");
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return bad("feedback file cannot be a symlink");
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut line = json!({"at": stamp, "source": source, "text": text, "corrections": corrections});
    if let Some(n) = note {
        line["note"] = json!(n);
    }
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)
        .map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    writeln!(f, "{line}").map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    Ok(json!({"recorded": corrections.len(), "file": "feedback.jsonl", "side_effect": true}))
}

struct RealEstate;

impl Component for RealEstate {
    fn id(&self) -> &str {
        "real-estate"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["listing.price", "property.search", "listing.read", "listing.feedback"]
    }
    fn invoke(&mut self, cap: &str, input: &Value, core: &mut Core) -> Result {
        match cap {
            "listing.feedback" => feedback(input),
            "listing.price" => {
                let texts = input["texts"].as_array().ok_or_else(|| acp::Error { code: "INVALID_INPUT", message: "'texts' must be an array".into() })?;
                let prices: Vec<Value> = texts
                    .iter()
                    .map(|t| {
                        // Everything under "detail" (ignored by reconciliation): listing-rules
                        // gives the same price fields from the same code.
                        let x = rules().extract(t.as_str().unwrap_or(""));
                        let found = x.price_in_million.is_some() || x.price_per_meter.is_some();
                        let j = x.to_json();
                        json!({"detail": {"label": null, "note": if found { "same price reader as listing-rules" } else { "no price found" },
                                          "price_in_million": j["price_in_million"], "price_per_meter_da": j["price_per_meter"],
                                          "price_kind": j["price_kind"], "price_notes": j["price_notes"], "plausible": j["price_plausible"],
                                          "property_type": j["property_type"]}})
                    })
                    .collect();
                Ok(json!({"prices": prices}))
            }
            "listing.read" => listing_read_with(input, adapter_installed(), |c, inp| core.call(c, inp)),
            _ => {
                let text = str_field(input, "text")?;
                let wanted = core.call("listing.extract", json!({"texts": [text]})).ok().and_then(|v| v["extractions"].get(0).cloned());
                let price = price::parse(text, None).map(|p| p.to_json());
                let notes = core.call("core.recall", json!({"query": text})).ok().and_then(|v| v["memories"].as_array().cloned()).unwrap_or_default();
                let mut looking_for = wanted.unwrap_or(Value::Null);
                if let (Some(o), Some(p)) = (looking_for.as_object_mut(), &price) {
                    o.insert("budget".into(), p.clone());
                }
                let nothing = looking_for.is_null() && notes.is_empty();
                Ok(json!({"status": if nothing { "abstained" } else { "ok" },
                          "reason": if nothing { json!("no listing Expert answered and nothing in memory matches") } else { Value::Null },
                          "looking_for": looking_for, "matching_notes": notes}))
            }
        }
    }
}

fn main() {
    acp::serve(RealEstate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("re-test-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn feedback_writes_to_expert_data_dir_and_falls_back_to_data_dir() {
        let tmp = temp_dir("fb");
        let exp = tmp.join("experts").join("real-estate");
        let root = tmp.join("root-data");

        let g = acp::Grant {
            raw: json!({"expert_data": exp.to_string_lossy(), "data": root.to_string_lossy()}),
            ..Default::default()
        };
        let payload = json!({
            "text": "فيلا للبيع 300 متر السعر 4 ملايير",
            "source": "crm-ui",
            "corrections": [{"field": "property_type", "chosen": "فيلا", "reason": "settled conflict"}]
        });
        let res = feedback_with_grant(&payload, &g).unwrap();
        assert_eq!(res["recorded"], 1);
        assert_eq!(res["file"], "feedback.jsonl");
        assert!(exp.join("feedback.jsonl").is_file());
        assert!(!root.join("feedback.jsonl").exists());

        let written = std::fs::read_to_string(exp.join("feedback.jsonl")).unwrap();
        let row: Value = serde_json::from_str(written.lines().next().unwrap()).unwrap();
        assert_eq!(row["source"], "crm-ui");
        assert_eq!(row["text"], "فيلا للبيع 300 متر السعر 4 ملايير");
        assert_eq!(row["corrections"][0]["field"], "property_type");
        assert_eq!(row["corrections"][0]["chosen"], "فيلا");

        let g_fallback = acp::Grant { raw: json!({"data": root.to_string_lossy()}), ..Default::default() };
        let res2 = feedback_with_grant(&payload, &g_fallback).unwrap();
        assert_eq!(res2["recorded"], 1);
        assert!(root.join("feedback.jsonl").is_file());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn feedback_rejects_bad_and_unbounded_inputs() {
        let tmp = temp_dir("fb-bad");
        let g = acp::Grant { raw: json!({"expert_data": tmp.to_string_lossy()}), ..Default::default() };

        assert_eq!(feedback_with_grant(&json!(["not-an-object"]), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "   ", "corrections": [{"field": "property_type", "chosen": "فيلا"}]}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "corrections": []}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "corrections": [{"field": "bad_field", "chosen": "x"}]}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "source": 123, "corrections": [{"field": "property_type", "chosen": "فيلا"}]}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "source": "s".repeat(201), "corrections": [{"field": "property_type", "chosen": "فيلا"}]}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "note": "n".repeat(1001), "corrections": [{"field": "property_type", "chosen": "فيلا"}]}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "corrections": [{"field": "location", "chosen": "c".repeat(501)}]}), &g).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(feedback_with_grant(&json!({"text": "villa", "corrections": [{"field": "property_type", "chosen": "فيلا", "options": "not-array"}]}), &g).unwrap_err().code, "INVALID_INPUT");

        let no_grant = acp::Grant::default();
        assert_eq!(
            feedback_with_grant(&json!({"text": "villa", "corrections": [{"field": "property_type", "chosen": "فيلا"}]}), &no_grant).unwrap_err().code,
            "NOT_READY"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn listing_read_surfaces_abstain_on_upstream_errors_and_preserves_happy_path() {
        let inp = json!({"texts": ["فيلا للبيع في وهران 4 ملايير 0661234567"]});

        // 1. Adapter absent -> no abstain, detail note explains absence
        let absent = listing_read_with(&inp, false, |_, _| unreachable!()).unwrap();
        assert!(absent["readings"][0].get("abstain").is_none());
        assert!(absent.get("abstain").is_none());

        // 2. Upstream text.generate error -> abstain: true
        let err_gen = listing_read_with(&inp, true, |cap, _| {
            assert_eq!(cap, "text.generate");
            acp::fail("UNAVAILABLE", "model server down")
        })
        .unwrap();
        assert_eq!(err_gen["readings"][0]["abstain"], true);
        assert_eq!(err_gen["abstain"], true);

        // 3. Upstream json.validate error -> abstain: true
        let err_val = listing_read_with(&inp, true, |cap, _| match cap {
            "text.generate" => Ok(json!({"text": "{}"})),
            "json.validate" => acp::fail("NOT_READY", "tools unavailable"),
            _ => unreachable!(),
        })
        .unwrap();
        assert_eq!(err_val["readings"][0]["abstain"], true);
        assert_eq!(err_val["abstain"], true);

        // 4. Happy path -> preserves exact normal schema with no abstain field
        let ok = listing_read_with(&inp, true, |cap, _| match cap {
            "text.generate" => Ok(json!({"text": "{\"property_type\":\"فيلا\"}", "model": "granite", "tokens_per_s": 42.0})),
            "json.validate" => Ok(json!({
                "valid": true,
                "repairs": [],
                "value": {
                    "property_type": "فيلا",
                    "status": "للبيع",
                    "deed_type": "عقد",
                    "location": "وهران",
                    "area_m2": 300,
                    "price_in_million": 4000,
                    "price_per_meter": null,
                    "phone": "0661-23-45-67"
                }
            })),
            _ => unreachable!(),
        })
        .unwrap();
        assert!(ok.get("abstain").is_none());
        assert!(ok["readings"][0].get("abstain").is_none());
        assert_eq!(ok["readings"][0]["property_type"]["label"], "فيلا");
        assert_eq!(ok["readings"][0]["price_in_million"], 4000.0);
        assert_eq!(ok["readings"][0]["phone"], "0661234567");
        assert_eq!(ok["readings"][0]["confidence"], 0.7);
    }
}
