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

/// One listing read by the model; no fields (and no abstention) when the model is absent.
fn model_read(text: &str, core: &mut Core) -> Value {
    let empty = |why: String| json!({"detail": {"label": null, "note": why}});
    if !adapter_installed() {
        return empty("the agency adapter is not installed on the active model".into());
    }
    let gen = core.call("text.generate", json!({"prompt": listing_prompt(text), "max_tokens": 200, "temperature": 0.0, "adapter": ADAPTER}));
    let Ok(g) = gen else { return empty(format!("language model: {}", gen.err().map(|e| e.message).unwrap_or_default())) };
    let schema = json!({"type": "object", "required": FIELDS});
    let checked = core.call("json.validate", json!({"text": g["text"], "schema": schema}));
    let Ok(c) = checked else { return empty("json.validate unavailable".into()) };
    if c["valid"] != true {
        return empty(format!("model output is not valid: {}", c["errors"]));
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

use acp::{str_field, Component, Core, Result};
use serde_json::{json, Value};

/// Fields a person may correct, and what each may hold.
const FEEDBACK_FIELDS: [&str; 7] = ["property_type", "deed_type", "status", "area_m2", "price_in_million", "price_per_meter", "location"];

/// 1.2.0 `listing.feedback`: a person's correction of what the readers found in a listing
/// (a conflict they settled, or a field they changed before saving). Appended to
/// `<data>/feedback/listing-corrections.jsonl`, which `training/learn_from_feedback.py`
/// turns into evaluation and training data. Nothing else is changed: the readers learn
/// when the data is used, not here.
fn feedback(input: &Value) -> Result {
    let bad = |m: &str| Err(acp::Error { code: "INVALID_INPUT", message: m.into() });
    let text = input["text"].as_str().map(str::trim).unwrap_or("");
    if text.is_empty() || text.chars().count() > 5000 {
        return bad("'text' must be a listing of 1 to 5000 characters");
    }
    let Some(corrections) = input["corrections"].as_array().filter(|c| !c.is_empty() && c.len() <= 20) else {
        return bad("'corrections' must be an array of 1 to 20 items");
    };
    for c in corrections {
        let field = c["field"].as_str().unwrap_or("");
        if !FEEDBACK_FIELDS.contains(&field) {
            return bad(&format!("unknown field '{field}'; one of {}", FEEDBACK_FIELDS.join(", ")));
        }
        if !(c["chosen"].is_string() || c["chosen"].is_number() || c["chosen"].is_null()) {
            return bad("'chosen' must be a string, a number or null");
        }
    }
    let grant = acp::Grant::from_env();
    let dir = grant.data_dir().ok_or(acp::Error { code: "NOT_READY", message: "no data folder granted".into() })?.join("feedback");
    std::fs::create_dir_all(&dir).map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let line = json!({"at": stamp, "source": input["source"].as_str().unwrap_or("unknown"), "text": text, "corrections": corrections});
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("listing-corrections.jsonl"))
        .map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    writeln!(f, "{line}").map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    Ok(json!({"recorded": corrections.len(), "file": "feedback/listing-corrections.jsonl", "side_effect": true}))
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
            "listing.read" => {
                let texts = input["texts"].as_array().ok_or_else(|| acp::Error { code: "INVALID_INPUT", message: "'texts' must be an array".into() })?;
                let readings: Vec<Value> = texts.iter().map(|t| model_read(t.as_str().unwrap_or(""), core)).collect();
                Ok(json!({"readings": readings}))
            }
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
