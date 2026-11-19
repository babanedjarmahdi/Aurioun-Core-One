//! Result verification and reconciliation across Experts.
//!
//! Each routed Expert answer is reduced to comparable fields (`{"label": x}` objects become
//! `x`; nested structures and nulls are skipped). Fields reported by two or more Experts are
//! compared: agreement raises trust, disagreement is reported as a conflict, never resolved
//! silently. An Expert that flags its own answer as `abstain` or with low confidence makes
//! the overall answer "uncertain" unless another Expert independently agrees.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Fields that describe an answer rather than being part of it.
const META_FIELDS: &[&str] = &["confidence", "abstain", "model_version"];

#[derive(Debug, Clone)]
pub struct Answer {
    pub source: String,
    pub fields: BTreeMap<String, Value>,
    pub confidence: Option<f64>,
    pub abstain: bool,
    /// Fills only fields no other answer gives; never votes against them.
    pub fallback: bool,
}

/// Reduce one Expert answer to comparable scalar fields.
pub fn flatten(source: &str, v: &Value, min_confidence: f64) -> Answer {
    let mut fields = BTreeMap::new();
    let mut confs = Vec::new();
    let mut abstain = v.get("abstain").and_then(Value::as_bool).unwrap_or(false);
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if META_FIELDS.contains(&k.as_str()) {
                continue;
            }
            match val {
                Value::Object(o) if o.contains_key("label") => {
                    if let Some(c) = o.get("confidence").and_then(Value::as_f64) {
                        confs.push(c);
                    }
                    if !o["label"].is_null() {
                        fields.insert(k.clone(), o["label"].clone());
                    }
                }
                Value::String(_) | Value::Number(_) | Value::Bool(_) => {
                    fields.insert(k.clone(), val.clone());
                }
                _ => {}
            }
        }
    }
    let confidence = v
        .get("confidence")
        .and_then(Value::as_f64)
        .or_else(|| (!confs.is_empty()).then(|| confs.iter().cloned().fold(f64::INFINITY, f64::min)));
    if confidence.map_or(false, |c| c < min_confidence) {
        abstain = true;
    }
    Answer { source: source.to_string(), fields, confidence, abstain, fallback: false }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0),
        _ => a == b,
    }
}

/// Merge answers. Returns (status, merged answer, per-field report).
pub fn reconcile(answers: &[Answer]) -> (String, Value, Value) {
    let mut by_field: BTreeMap<&str, Vec<(&str, &Value)>> = BTreeMap::new();
    for a in answers.iter().filter(|a| !a.fallback) {
        for (k, v) in &a.fields {
            by_field.entry(k.as_str()).or_default().push((a.source.as_str(), v));
        }
    }
    // Fallback readers only fill fields nobody else gave.
    let mut filled: BTreeMap<String, (String, Value)> = BTreeMap::new();
    for a in answers.iter().filter(|a| a.fallback && !a.abstain) {
        for (k, v) in &a.fields {
            if !by_field.contains_key(k.as_str()) && !filled.contains_key(k) {
                filled.insert(k.clone(), (a.source.clone(), v.clone()));
            }
        }
    }
    let answers: Vec<&Answer> = answers.iter().filter(|a| !a.fallback).collect();
    let mut merged = Map::new();
    let mut report = Map::new();
    let mut conflicts = Vec::new();
    let mut corroborated = 0usize;
    for (field, vals) in &by_field {
        let first = vals[0].1;
        let agree = vals.iter().all(|(_, v)| same(v, first));
        let sources: Map<String, Value> = vals.iter().map(|(s, v)| (s.to_string(), (*v).clone())).collect();
        if vals.len() > 1 && !agree {
            conflicts.push(field.to_string());
            merged.insert(field.to_string(), Value::Null);
            report.insert(field.to_string(), json!({"status": "conflict", "values": sources}));
        } else {
            if vals.len() > 1 {
                corroborated += 1;
            }
            merged.insert(field.to_string(), first.clone());
            let status = if vals.len() > 1 { "agreed" } else { "single-source" };
            report.insert(field.to_string(), json!({"status": status, "values": sources}));
        }
    }
    for (k, (src, v)) in &filled {
        merged.insert(k.clone(), v.clone());
        report.insert(k.clone(), json!({"status": "fallback", "values": {src.clone(): v}}));
    }
    let all_abstain = !answers.is_empty() && answers.iter().all(|a| a.abstain);
    let any_abstain = answers.iter().any(|a| a.abstain);
    let status = if answers.is_empty() {
        "error"
    } else if !conflicts.is_empty() {
        "conflict"
    } else if all_abstain || (any_abstain && corroborated == 0) {
        "uncertain"
    } else {
        "ok"
    };
    (status.to_string(), Value::Object(merged), json!({"fields": report, "conflicts": conflicts}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_labels_and_scalars() {
        let a = flatten(
            "clf",
            &json!({"property_type": {"label": "شقة", "confidence": 0.9}, "status": {"label": "للإيجار", "confidence": 0.8}, "abstain": false}),
            0.6,
        );
        assert_eq!(a.fields["property_type"], json!("شقة"));
        assert_eq!(a.confidence, Some(0.8));
        assert!(!a.abstain);
        let r = flatten("rules", &json!({"property_type": "شقة", "area_m2": 80, "phone": null, "confidence": 0.5}), 0.6);
        assert!(r.abstain, "low confidence counts as abstention");
        assert!(!r.fields.contains_key("phone"));
    }

    #[test]
    fn agreement_conflict_and_uncertainty() {
        let a = flatten("a", &json!({"t": {"label": "x", "confidence": 0.9}}), 0.6);
        let b = flatten("b", &json!({"t": "x", "area": 80.0, "confidence": 0.9}), 0.6);
        let (s, merged, _) = reconcile(&[a.clone(), b]);
        assert_eq!(s, "ok");
        assert_eq!(merged["t"], "x");
        assert_eq!(merged["area"], 80.0);

        let c = flatten("c", &json!({"t": "y", "confidence": 0.9}), 0.6);
        let (s, merged, rep) = reconcile(&[a.clone(), c]);
        assert_eq!(s, "conflict");
        assert!(merged["t"].is_null());
        assert_eq!(rep["conflicts"][0], "t");

        let low = flatten("low", &json!({"t": {"label": "x", "confidence": 0.3}}), 0.6);
        assert_eq!(reconcile(&[low.clone()]).0, "uncertain");
        // an independent agreeing Expert lifts the uncertainty
        assert_eq!(reconcile(&[low, a]).0, "ok");
        assert_eq!(reconcile(&[]).0, "error");
    }

    #[test]
    fn numbers_compare_numerically() {
        let a = flatten("a", &json!({"area": 80}), 0.0);
        let b = flatten("b", &json!({"area": 80.0}), 0.0);
        assert_eq!(reconcile(&[a, b]).0, "ok");
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fallback_fills_gaps_and_never_conflicts() {
        let rules = flatten("rules", &json!({"property_type": "منزل", "price_in_million": 1250}), 0.6);
        let mut model = flatten("model (fallback)", &json!({"property_type": "أرض", "phone": "0661234567", "confidence": 0.7}), 0.6);
        model.fallback = true;
        let (status, merged, report) = reconcile(&[rules, model]);
        assert_eq!(status, "ok", "the model disagrees on the type but does not vote");
        assert_eq!(merged["property_type"], "منزل");
        assert_eq!(merged["phone"], "0661234567");
        assert_eq!(report["fields"]["phone"]["status"], "fallback");
    }
}
