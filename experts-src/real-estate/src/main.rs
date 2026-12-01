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

/// The system turn and schema block the v3 adapter was trained under
/// (training/build_agency_lora.py). Kept byte-identical to the training text: an Expert whose
/// prompt drifts from the adapter's training text answers worse for reasons no metric shows.
const SYSTEM_PROMPT: &str = "أنت خبير عقاري جزائري. تقرأ نص إعلان عقاري كما كتبه صاحب المكتب وتخرج JSON فقط، من غير شرح ولا تعليق. لا تخمّن: ما لا يقوله النص يكون null. المساحة الكلية هي مجموع أجزاء الأرض عند تعدد العقود. سعر «للمتر» بالدينار للمتر المربع.";
const SCHEMA_BLOCK: &str = r#"{"property_type":"أرض|جنان|مستثمرة|استصلاح فلاحي|مزرعة|بلاطفورم|كركاس|سومي فيني|سومي فيني افونسي|منزل|فيلا|شقة|ستوديو|محل تجاري|كراج|مستودع|عمارة|كذا+كذا|null","status":"متوفر|للإيجار|مبادلة","deed_type":"acte_notarie|livret_foncier|certificat_possession|decision_attribution|acte_sous_seing_prive|papier_timbre|non_specifie|mixed","area_m2":"المساحة الكلية م² (مجموع الأجزاء)","area_parts":"[{\"deed_type\":..,\"area_m2\":..}] عند تعدد العقود، وإلا []","price_asking":"{\"total_million\":N|null,\"per_meter\":N|null} المطلوب؛ للمتر=دج/م² (14 للمتر=14000)","price_bargain":"{\"total_million\":N|null,\"per_meter\":N|null} عطاولو/عطاو/وصلت لـ","price_estimated":"{\"total_million\":N|null,\"per_meter\":N|null} قومولو/التقويم","deal":"null أو {\"intent\":\"exchange\"|\"sell_or_exchange\"|\"sell_to_buy\",\"wants_type\":..,\"wants_area_m2\":..,\"top_up_million\":..}","utilities":"[ماء,بئر,كهرباء,غاز,صرف صحي,إنترنت]","location":"المكان كما كُتب أو null","phone":"الهاتف كما كُتب أو null"}"#;

fn listing_prompt(text: &str) -> String {
    // Byte-for-byte what training/build_agency_lora.py builds: "المخطط: " + compact JSON, no
    // newline after the colon. A prompt that drifts from the training text costs accuracy for
    // reasons no metric shows.
    format!("المخطط: {}\n\nالإعلان:\n{}", SCHEMA_BLOCK, text.trim())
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
    let gen = call("text.generate", json!({"system": SYSTEM_PROMPT, "prompt": listing_prompt(text), "max_tokens": 460, "temperature": 0.0, "adapter": ADAPTER}));
    let g = match gen {
        Ok(g) => g,
        Err(e) => return abstained(format!("language model: {}", e.message)),
    };
    // The keys of SCHEMA_BLOCK (the adapter's training schema), not the older flat prompts.
    const MODEL_FIELDS: [&str; 12] = [
        "property_type", "status", "deed_type", "area_m2", "area_parts", "price_asking",
        "price_bargain", "price_estimated", "deal", "utilities", "location", "phone",
    ];
    let schema = json!({"type": "object", "required": MODEL_FIELDS});
    let checked = call("json.validate", json!({"text": g["text"], "schema": schema}));
    let c = match checked {
        Ok(c) => c,
        Err(e) => return abstained(format!("json.validate: {}", e.message)),
    };
    if c["valid"] != true {
        return abstained(format!("model output is not valid: {}", c["errors"]));
    }
    let v = &c["value"];
    // The schema asks for price_asking {total_million, per_meter}; the older flat keys are
    // still accepted so a model or fixture written before the change keeps working.
    let asking = &v["price_asking"];
    let total = asking["total_million"].as_f64().or_else(|| v["price_in_million"].as_f64());
    let meter = asking["per_meter"].as_f64().or_else(|| v["price_per_meter"].as_f64());
    json!({
        "property_type": v["property_type"].as_str().map(|t| json!({"label": t, "confidence": 0.7})).unwrap_or(Value::Null),
        "price_in_million": total.map(|x| json!(x)).unwrap_or(Value::Null),
        "price_per_meter": meter.map(|x| json!(x)).unwrap_or(Value::Null),
        "phone": v["phone"].as_str().map(|p| json!(p.chars().filter(|c| c.is_ascii_digit()).collect::<String>())).unwrap_or(Value::Null),
        "confidence": 0.7,
        "detail": {"label": null, "deed_type": v["deed_type"], "status": v["status"], "location": v["location"], "area_m2": v["area_m2"],
                   "area_parts": v["area_parts"], "deal": v["deal"], "utilities": v["utilities"],
                   "price_bargain": v["price_bargain"], "price_estimated": v["price_estimated"],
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

/// Minimal FIPS 180-4 SHA-256 hex digest so `real-estate` keeps its zero-crypto-dep build
/// and produces the exact same deterministic correction ids as `core/src/feedback.rs`.
fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = input.to_vec();
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|w| format!("{w:08x}")).collect()
}

/// Deterministic 16-hex-char id for a normalized `(text, field, chosen)` correction.
fn correction_id(text: &str, field: &str, chosen: &Value) -> String {
    let norm_text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let norm_field = field.trim();
    let norm_chosen = match chosen {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    };
    let digest = sha256_hex(format!("{norm_text}\0{norm_field}\0{norm_chosen}").as_bytes());
    digest[..16].to_string()
}

/// 1.2.0+ `listing.feedback`: a person's correction of what the readers found in a listing
/// (a conflict they settled, or a field they changed before saving). Appended to
/// `<expert_data>/feedback.jsonl` (falling back to `<data>/feedback.jsonl`), preserving the
/// JSONL record shape (`id`, `at`, `source`, `text`, `corrections`). Re-recording the same
/// correction is idempotent.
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

    // Collect existing correction ids (including deriving ids for 1.2.0 lines that lack `id`).
    let mut seen_ids = std::collections::HashSet::<String>::new();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        for raw_line in existing.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(val) = serde_json::from_str::<Value>(raw_line) else { continue };
            if matches!(val.get("kind").and_then(Value::as_str), Some("verified" | "rejected")) {
                continue;
            }
            if let Some(id) = val.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                seen_ids.insert(id.to_string());
            } else if let (Some(t), Some(arr)) = (val.get("text").and_then(Value::as_str), val.get("corrections").and_then(Value::as_array)) {
                for c in arr {
                    if let Some(f) = c.get("field").and_then(Value::as_str) {
                        let ch = c.get("chosen").unwrap_or(&Value::Null);
                        seen_ids.insert(correction_id(t, f, ch));
                    }
                }
            }
        }
    }

    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut ids: Vec<String> = Vec::with_capacity(corrections.len());
    let mut to_write: Vec<Value> = Vec::new();
    for c in corrections {
        let field = c.get("field").and_then(Value::as_str).unwrap_or("");
        let chosen = c.get("chosen").unwrap_or(&Value::Null);
        let id = correction_id(text, field, chosen);
        ids.push(id.clone());
        if seen_ids.insert(id.clone()) {
            let mut line = json!({"id": id, "at": stamp, "source": source, "text": text, "corrections": [c]});
            if let Some(n) = note {
                line["note"] = json!(n);
            }
            to_write.push(line);
        }
    }

    if to_write.is_empty() {
        return Ok(json!({
            "recorded": 0,
            "duplicate": true,
            "id": ids[0],
            "ids": ids,
            "file": "feedback.jsonl",
            "side_effect": false
        }));
    }

    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)
        .map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    for line in &to_write {
        writeln!(f, "{line}").map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
    }
    Ok(json!({
        "recorded": to_write.len(),
        "duplicate": false,
        "id": ids[0],
        "ids": ids,
        "file": "feedback.jsonl",
        "side_effect": true
    }))
}

/// The workbook name: the attachment's own name (or a given one) with `.xlsx`, confined to
/// one harmless file name.
fn output_name(requested: &str, source: &std::path::Path) -> String {
    let raw = if requested.trim().is_empty() {
        source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "export".into())
    } else {
        requested.trim().to_string()
    };
    let stem = std::path::Path::new(&raw).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(raw);
    let mut clean: String = stem.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).take(80).collect();
    clean = clean.trim().trim_matches('.').trim().to_string();
    if clean.is_empty() {
        clean = "export".into();
    }
    format!("{clean}.xlsx")
}

fn json_table(text: &str, jsonl: bool) -> std::result::Result<(Vec<String>, Vec<Vec<String>>), String> {
    let items: Vec<Value> = if jsonl {
        text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).map_err(|e| e.to_string())).collect::<std::result::Result<_, _>>()?
    } else {
        match serde_json::from_str::<Value>(text).map_err(|e| e.to_string())? {
            Value::Array(a) => a,
            Value::Object(o) => o.get("rows").and_then(Value::as_array).cloned().unwrap_or_else(|| vec![Value::Object(o)]),
            other => vec![other],
        }
    };
    let mut columns: Vec<String> = Vec::new();
    for it in &items {
        for k in it.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
            if !columns.contains(&k) {
                columns.push(k);
            }
        }
    }
    let cell = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let rows = items.iter().map(|it| columns.iter().map(|c| cell(it.get(c).unwrap_or(&Value::Null))).collect::<Vec<_>>()).collect();
    Ok((columns, rows))
}

/// `listing.export`: dump a real-estate file (KML from Google Earth, CSV, JSON, XLSX) into an
/// Excel workbook. The conversion is deterministic; the request that reaches it is routed
/// by the encoder's embeddings, not by keywords.
/// Read one source file as a table (columns + rows), by its extension.
fn export_table(path: &std::path::Path) -> std::result::Result<(Vec<String>, Vec<Vec<String>>), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() > 50 << 20 {
        return Err("file larger than 50 MB".into());
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    match ext.as_str() {
        "kml" => Ok(tools::table::parse_kml(&text)),
        "csv" | "tsv" | "txt" | "md" => {
            let all = tools::table::parse_csv(&text);
            let mut it = all.into_iter();
            let columns = it.next().unwrap_or_default();
            Ok((columns, it.collect()))
        }
        "xlsx" | "xlsm" => tools::table::parse_xlsx(&bytes, None),
        "json" => json_table(&text, false),
        "jsonl" => json_table(&text, true),
        "docx" | "html" | "htm" => {
            // A document has no columns: each line becomes a row in a single "Text" column.
            let v = tools::table::extract(path, 200_000)?;
            let body = v["text"].as_str().unwrap_or("");
            let rows: Vec<Vec<String>> = body.lines().map(|l| vec![l.to_string()]).collect();
            Ok((vec!["Text".to_string()], rows))
        }
        other => Err(format!("unsupported file type '.{other}' (kml, csv, tsv, txt, md, json, jsonl, xlsx, docx, html)")),
    }
}

/// `listing.export`: dump one or more files (KML from Google Earth, CSV/TSV, JSON/JSONL,
/// XLSX, DOCX/HTML text) into an Excel workbook. Several files become one sheet each, or a
/// single merged sheet with a `Source` column (`merge: true`). Deterministic; the request
/// that reaches it is routed by the encoder's embeddings, not by keywords.
fn listing_export_with(input: &Value, grant: &acp::Grant) -> Result {
    let bad = |m: &str| Err(acp::Error { code: "INVALID_INPUT", message: m.into() });

    // Sources: the new `files` array, or the legacy single `source`.
    let mut sources: Vec<(std::path::PathBuf, String)> = Vec::new();
    if let Some(arr) = input.get("files").and_then(Value::as_array) {
        if arr.len() > 32 {
            return bad("at most 32 files per export");
        }
        for f in arr {
            let (p, given) = match f {
                Value::String(s) => (s.as_str(), ""),
                Value::Object(o) => (
                    o.get("path").and_then(Value::as_str).unwrap_or(""),
                    o.get("name").and_then(Value::as_str).unwrap_or(""),
                ),
                _ => return bad("each entry of 'files' must be a path or {path, name}"),
            };
            if p.trim().is_empty() {
                continue;
            }
            let resolved = grant.readable(p).map_err(|e| acp::Error { code: "INVALID_INPUT", message: e.message })?;
            let name = if given.trim().is_empty() {
                resolved.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "file".into())
            } else {
                given.to_string()
            };
            sources.push((resolved, name));
        }
    }
    if sources.is_empty() {
        let source = input.get("source").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if source.is_empty() {
            return bad("'files' (or 'source') is required: attach at least one file to convert");
        }
        let resolved = grant.readable(source).map_err(|e| acp::Error { code: "INVALID_INPUT", message: e.message })?;
        let name = input.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()).map(|n| n.to_string())
            .or_else(|| resolved.file_stem().map(|s| s.to_string_lossy().to_string()))
            .unwrap_or_else(|| "file".into());
        sources.push((resolved, name));
    }

    // Parse every source.
    let mut parsed: Vec<(String, Vec<String>, Vec<Vec<String>>)> = Vec::new();
    for (path, name) in &sources {
        let (cols, rows) = export_table(path).map_err(|e| acp::Error { code: "INVALID_INPUT", message: format!("{}: {e}", path.display()) })?;
        if rows.is_empty() {
            continue;
        }
        // Sheet names read better without the extension; the file list keeps the stem too.
        let sheet = std::path::Path::new(name).file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| name.clone());
        parsed.push((sheet, cols, rows));
    }
    if parsed.is_empty() {
        return bad("the attached files have no rows to export");
    }

    let merge = input.get("merge").and_then(Value::as_bool).unwrap_or(false);
    let sheets: Vec<(String, Vec<String>, Vec<Vec<String>>)> = if merge {
        let mut columns = vec!["Source".to_string()];
        for (_, cols, _) in &parsed {
            for c in cols {
                if !columns.iter().any(|x| x == c) {
                    columns.push(c.clone());
                }
            }
        }
        let mut rows: Vec<Vec<String>> = Vec::new();
        for (name, cols, rs) in &parsed {
            for r in rs {
                let mut row = vec![name.clone()];
                for c in columns.iter().skip(1) {
                    let idx = cols.iter().position(|x| x == c);
                    row.push(idx.and_then(|i| r.get(i).cloned()).unwrap_or_default());
                }
                rows.push(row);
            }
        }
        vec![("All files".to_string(), columns, rows)]
    } else {
        parsed.clone()
    };

    let dest_arg = input.get("dest").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let dest_dir = if dest_arg.is_empty() { grant.writable(".") } else { grant.writable(dest_arg) }
        .map_err(|e| acp::Error { code: "INVALID_INPUT", message: e.message })?;
    let requested = input.get("name").and_then(Value::as_str).unwrap_or("");
    let wanted = if sources.len() == 1 {
        output_name(requested, &sources[0].0)
    } else {
        let base = if requested.trim().is_empty() {
            let first = sources[0].0.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "export".into());
            format!("{first}-and-{}", sources.len().saturating_sub(1))
        } else {
            requested.to_string()
        };
        let stem = std::path::Path::new(&base).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(base);
        let clean: String = stem.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).take(80).collect();
        format!("{}.xlsx", if clean.trim().is_empty() { "export" } else { clean.trim() })
    };
    let mut out_path = dest_dir.join(&wanted);
    if out_path.exists() {
        let stem = wanted.strip_suffix(".xlsx").unwrap_or(&wanted).to_string();
        for n in 2..1000 {
            let candidate = dest_dir.join(format!("{stem} ({n}).xlsx"));
            if !candidate.exists() {
                out_path = candidate;
                break;
            }
        }
    }
    let plan = json!({
        "action": "listing.export",
        "files": parsed.iter().map(|(n, _, r)| json!({"name": n, "rows": r.len()})).collect::<Vec<_>>(),
        "dest": out_path.display().to_string(),
        "mode": if merge { "merge" } else { "sheets" },
        "sheets": sheets.iter().map(|(n, _, _)| n.clone()).collect::<Vec<_>>()
    });
    if grant.approval_required() && !acp::approved(input) {
        return acp::needs_approval(plan);
    }
    let written = tools::table::write_workbook(&out_path, &sheets)
        .map_err(|e| acp::Error { code: "INTERNAL", message: e })?;
    Ok(json!({
        "status": "ok",
        "path": out_path.display().to_string(),
        "files": parsed.iter().map(|(n, cols, r)| json!({"name": n, "rows": r.len(), "columns": cols})).collect::<Vec<_>>(),
        "sheets": written["sheets"],
        "rows": written["rows_written"],
        "mode": if merge { "merge" } else { "sheets" },
        "bytes": written["bytes"],
        "side_effect": true
    }))
}

fn listing_export(input: &Value) -> Result {
    listing_export_with(input, &acp::Grant::from_env())
}

struct RealEstate;

impl Component for RealEstate {
    fn id(&self) -> &str {
        "real-estate"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["listing.price", "property.search", "listing.read", "listing.feedback", "listing.export"]
    }
    fn invoke(&mut self, cap: &str, input: &Value, core: &mut Core) -> Result {
        match cap {
            "listing.feedback" => feedback(input),
            "listing.export" => listing_export(input),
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
    fn export_names_are_confined_to_one_xlsx_file_name() {
        let src = PathBuf::from(r"C:\data\myplaces.kml");
        assert_eq!(output_name("", &src), "myplaces.xlsx");
        assert_eq!(output_name("عقارات وهران.kml", &src), "عقارات وهران.xlsx");
        for bad in ["..\\..\\evil", "a/b", "x:y", "   "] {
            let n = output_name(bad, &src);
            assert!(n.ends_with(".xlsx"));
            assert!(!n.contains(['/', '\\', ':']), "{n}");
            assert!(n.len() > 5);
        }
    }

    #[test]
    fn json_rows_become_a_table_with_every_key_a_column() {
        let (cols, rows) = json_table(r#"[{"a":1,"b":"x"},{"b":"y","c":true}]"#, false).unwrap();
        assert_eq!(cols, vec!["a", "b", "c"]);
        assert_eq!(rows, vec![vec!["1", "x", ""], vec!["", "y", "true"]]);
        let (cols, rows) = json_table("{\"a\":1}\n{\"a\":2}\n", true).unwrap();
        assert_eq!(cols, vec!["a"]);
        assert_eq!(rows, vec![vec!["1"], vec!["2"]]);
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

    #[test]
    fn feedback_returns_stable_id_and_is_idempotent() {
        let tmp = temp_dir("fb-idemp");
        let g = acp::Grant { raw: json!({"expert_data": tmp.to_string_lossy()}), ..Default::default() };
        let payload = json!({
            "text": "فيلا للبيع 300 متر السعر 4 ملايير",
            "source": "crm-ui",
            "corrections": [{"field": "property_type", "chosen": "فيلا", "reason": "settled conflict"}]
        });
        let r1 = feedback_with_grant(&payload, &g).unwrap();
        assert_eq!(r1["recorded"], 1);
        assert_eq!(r1["duplicate"], false);
        assert_eq!(r1["side_effect"], true);
        let id = r1["id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 16);
        assert_eq!(r1["ids"][0], id);

        // Re-recording the exact same correction is idempotent: 0 recorded, same id, 1 line in file.
        let r2 = feedback_with_grant(&payload, &g).unwrap();
        assert_eq!(r2["recorded"], 0);
        assert_eq!(r2["duplicate"], true);
        assert_eq!(r2["side_effect"], false);
        assert_eq!(r2["id"], id);
        let written = std::fs::read_to_string(tmp.join("feedback.jsonl")).unwrap();
        assert_eq!(written.lines().count(), 1);

        // Pre-existing 1.2.0 line without `id` also prevents duplicate append.
        let legacy_path = tmp.join("legacy");
        std::fs::create_dir_all(&legacy_path).unwrap();
        let legacy_file = legacy_path.join("feedback.jsonl");
        std::fs::write(
            &legacy_file,
            "{\"at\":1700000000,\"source\":\"crm-ui\",\"text\":\"فيلا للبيع 300 متر السعر 4 ملايير\",\"corrections\":[{\"field\":\"property_type\",\"chosen\":\"فيلا\"}]}\n",
        ).unwrap();
        let g_legacy = acp::Grant { raw: json!({"expert_data": legacy_path.to_string_lossy()}), ..Default::default() };
        let r3 = feedback_with_grant(&payload, &g_legacy).unwrap();
        assert_eq!(r3["recorded"], 0);
        assert_eq!(r3["duplicate"], true);
        assert_eq!(r3["id"], id);
        assert_eq!(std::fs::read_to_string(&legacy_file).unwrap().lines().count(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
