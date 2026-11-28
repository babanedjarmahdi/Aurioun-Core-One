//! Result verification and reconciliation across Experts.
//!
//! Each routed Expert answer is reduced to comparable fields (`{"label": x}` objects become
//! `x`; nested structures and nulls are skipped). Fields reported by two or more Experts are
//! compared: agreement raises trust, disagreement is a conflict. A conflict is resolved only
//! when every disagreeing Expert declares a measured accuracy for that field (manifest
//! `accuracy`) and one value's best accuracy beats every other by at least
//! [`RESOLVE_MARGIN`]: the field is then reported as "resolved", with every value and the
//! reason, never silently. An Expert that flags its own answer as `abstain` or with low
//! confidence makes the overall answer "uncertain" unless another Expert independently agrees.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Fields that describe an answer rather than being part of it.
const META_FIELDS: &[&str] = &["confidence", "abstain", "model_version"];

/// A disagreement is settled by measured accuracy only when the gap is at least this large.
pub const RESOLVE_MARGIN: f64 = 0.05;

#[derive(Debug, Clone)]
pub struct Answer {
    pub source: String,
    pub fields: BTreeMap<String, Value>,
    pub confidence: Option<f64>,
    pub abstain: bool,
    /// Fills only fields no other answer gives; never votes against them.
    pub fallback: bool,
    /// Measured accuracy per field, from the manifest (empty: none declared).
    pub accuracy: BTreeMap<String, f64>,
}

/// The value to keep when Experts disagree on `field`, by declared accuracy; None when an
/// Expert declares none for it or no value is clearly more accurate.
fn resolve<'a>(vals: &[(&'a str, &'a Value)], accuracy: &BTreeMap<&str, &BTreeMap<String, f64>>, field: &str) -> Option<(&'a str, &'a Value, f64, f64)> {
    let acc = |s: &str| accuracy.get(s).and_then(|m| m.get(field)).copied();
    if vals.iter().any(|(s, _)| acc(s).is_none()) {
        return None;
    }
    // best accuracy behind each distinct value
    let mut groups: Vec<(&str, &Value, f64)> = Vec::new();
    for &(s, v) in vals {
        let a = acc(s).unwrap();
        match groups.iter_mut().find(|g| same(g.1, v)) {
            Some(g) if a > g.2 => *g = (s, v, a),
            Some(_) => {}
            None => groups.push((s, v, a)),
        }
    }
    groups.sort_by(|x, y| y.2.total_cmp(&x.2));
    let (best, second) = (groups[0], groups.get(1)?);
    (best.2 - second.2 >= RESOLVE_MARGIN).then_some((best.0, best.1, best.2, second.2))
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
                    if !o["label"].is_null() {
                        if let Some(c) = o.get("confidence").and_then(Value::as_f64) {
                            confs.push(c);
                        }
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
    Answer { source: source.to_string(), fields, confidence, abstain, fallback: false, accuracy: BTreeMap::new() }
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
    let fallbacks: Vec<&Answer> = answers.iter().filter(|a| a.fallback).collect();
    let answers: Vec<&Answer> = answers.iter().filter(|a| !a.fallback).collect();
    let accuracy: BTreeMap<&str, &BTreeMap<String, f64>> = answers.iter().map(|a| (a.source.as_str(), &a.accuracy)).collect();
    let mut merged = Map::new();
    let mut report = Map::new();
    let mut conflicts = Vec::new();
    let mut resolved = Vec::new();
    let mut corroborated = 0usize;
    for (field, vals) in &by_field {
        let first = vals[0].1;
        let agree = vals.iter().all(|(_, v)| same(v, first));
        let sources: Map<String, Value> = vals.iter().map(|(s, v)| (s.to_string(), (*v).clone())).collect();
        if vals.len() > 1 && !agree {
            match resolve(vals, &accuracy, field) {
                Some((src, v, best, next)) => {
                    resolved.push(field.to_string());
                    merged.insert(field.to_string(), v.clone());
                    report.insert(field.to_string(), json!({"status": "resolved", "values": sources, "chosen": src,
                        "reason": format!("measured accuracy {best:.2} against {next:.2}")}));
                }
                None => {
                    conflicts.push(field.to_string());
                    merged.insert(field.to_string(), Value::Null);
                    report.insert(field.to_string(), json!({"status": "conflict", "values": sources}));
                }
            }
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
        if !fallbacks.is_empty() && (!merged.is_empty() || fallbacks.iter().any(|a| a.abstain)) {
            "uncertain"
        } else {
            "error"
        }
    } else if !conflicts.is_empty() {
        "conflict"
    } else if all_abstain || (any_abstain && corroborated == 0) {
        "uncertain"
    } else {
        "ok"
    };
    (status.to_string(), Value::Object(merged), json!({"fields": report, "conflicts": conflicts, "resolved": resolved}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ans(source: &str, fields: Value, acc: &[(&str, f64)]) -> Answer {
        let mut a = flatten(source, &fields, 0.0);
        a.accuracy = acc.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        a
    }

    #[test]
    fn conflicts_resolved_only_by_clearly_higher_measured_accuracy() {
        // rules 0.91 vs classifier 0.82 on the deed: rules' value, reported as resolved
        let a = ans("rules", json!({"deed_type": "acte_notarie", "property_type": "أرض"}), &[("deed_type", 0.91), ("property_type", 0.94)]);
        let b = ans("clf", json!({"deed_type": {"label": "non_specifie", "confidence": 0.9}, "property_type": {"label": "أرض", "confidence": 0.9}}), &[("deed_type", 0.82)]);
        let (status, merged, report) = reconcile(&[a.clone(), b.clone()]);
        assert_eq!(status, "ok");
        assert_eq!(merged["deed_type"], json!("acte_notarie"));
        assert_eq!(report["fields"]["deed_type"]["status"], json!("resolved"));
        assert_eq!(report["fields"]["deed_type"]["chosen"], json!("rules"));
        assert_eq!(report["resolved"], json!(["deed_type"]));
        // a gap under the margin stays a conflict
        let c = ans("clf", json!({"deed_type": "non_specifie"}), &[("deed_type", 0.88)]);
        let (status, merged, _) = reconcile(&[a.clone(), c]);
        assert_eq!((status.as_str(), &merged["deed_type"]), ("conflict", &Value::Null));
        // an Expert without a declared accuracy for the field: conflict
        let d = ans("llm", json!({"deed_type": "livret_foncier"}), &[]);
        let (status, _, _) = reconcile(&[a, d]);
        assert_eq!(status, "conflict");
    }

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

    #[test]
    fn null_label_low_confidence_does_not_poison_non_null_fields() {
        let a = flatten(
            "clf",
            &json!({
                "property_type": {"label": "شقة", "confidence": 0.92},
                "deed_type": {"label": null, "confidence": 0.25},
                "abstain": false
            }),
            0.6,
        );
        assert_eq!(a.confidence, Some(0.92));
        assert!(!a.abstain);
        assert_eq!(a.fields["property_type"], "شقة");
        assert!(!a.fields.contains_key("deed_type"));
    }

    #[test]
    fn fallback_only_answers_preserve_fields_as_uncertain_not_error() {
        let mut fb = flatten("re:listing.read (fallback)", &json!({"property_type": "فيلا", "area_m2": 300, "confidence": 0.75}), 0.6);
        fb.fallback = true;
        let (status, merged, _) = reconcile(&[fb]);
        assert_eq!(status, "uncertain");
        assert_eq!(merged["property_type"], "فيلا");
        assert_eq!(merged["area_m2"], 300);
    }

    #[test]
    fn distinct_capability_source_keys_prevent_accuracy_overwrite() {
        let mut a1 = flatten("exp:cap1", &json!({"f": "v1"}), 0.0);
        a1.accuracy = [("f".into(), 0.95)].into();
        let mut a2 = flatten("exp:cap2", &json!({"f": "v2"}), 0.0);
        a2.accuracy = [("f".into(), 0.70)].into();
        let (status, merged, report) = reconcile(&[a1, a2]);
        assert_eq!(status, "ok");
        assert_eq!(merged["f"], "v1");
        assert_eq!(report["fields"]["f"]["chosen"], "exp:cap1");
    }
}
