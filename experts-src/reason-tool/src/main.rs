//! reason: deterministic decision-making and logic for every component. Each answer
//! carries its explanation, so a choice can be checked, not just trusted.
//!
//! - reason.decide   weighted decision matrix (maximise / minimise / target / match)
//! - reason.rules    forward-chaining if/then rules over facts, with the chain of firings
//! - reason.compare  field-by-field comparison of two records

use acp::{invalid, Component, Core, Result};
use serde_json::{json, Map, Value};

fn as_f(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().replace(',', ".").parse().ok()))
}

/// Score of each option in [0, 1] per criterion, then the weighted sum.
pub fn decide(input: &Value) -> Result {
    let options = input["options"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| acp::Error { code: "INVALID_INPUT", message: "'options' must be a non-empty array".into() })?;
    let criteria = input["criteria"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| acp::Error { code: "INVALID_INPUT", message: "'criteria' must be a non-empty array".into() })?;
    let total_w: f64 = criteria.iter().map(|c| c["weight"].as_f64().unwrap_or(1.0).max(0.0)).sum();
    if total_w <= 0.0 {
        return invalid("criteria weights must add up to more than 0");
    }
    let name = |o: &Value, i: usize| o["name"].as_str().map(String::from).unwrap_or(format!("option {}", i + 1));
    let mut scores = vec![0.0; options.len()];
    let mut detail: Vec<Map<String, Value>> = vec![Map::new(); options.len()];
    let mut missing = Vec::new();
    for c in criteria {
        let cname = c["name"].as_str().unwrap_or("");
        let w = c["weight"].as_f64().unwrap_or(1.0).max(0.0) / total_w;
        let goal = c["goal"].as_str().unwrap_or("max");
        let vals: Vec<Option<f64>> = options.iter().map(|o| as_f(&o["values"][cname])).collect();
        let (lo, hi) = vals.iter().flatten().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
        for (i, o) in options.iter().enumerate() {
            let s = match goal {
                "match" => {
                    let want = &c["target"];
                    let got = &o["values"][cname];
                    if got.is_null() { None } else { Some(if got == want || (got.as_str().zip(want.as_str()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))) { 1.0 } else { 0.0 }) }
                }
                "target" => vals[i].zip(as_f(&c["target"])).map(|(v, t)| {
                    let span = (hi - lo).max((t.abs() * 0.1).max(1e-9));
                    (1.0 - (v - t).abs() / span).max(0.0)
                }),
                "min" => vals[i].map(|v| if hi > lo { (hi - v) / (hi - lo) } else { 1.0 }),
                _ => vals[i].map(|v| if hi > lo { (v - lo) / (hi - lo) } else { 1.0 }),
            };
            match s {
                Some(s) => {
                    scores[i] += w * s;
                    detail[i].insert(cname.into(), json!({"score": (s * 1000.0).round() / 1000.0, "weighted": (w * s * 1000.0).round() / 1000.0}));
                }
                None => missing.push(json!({"option": name(o, i), "criterion": cname})),
            }
        }
    }
    let mut ranking: Vec<(usize, f64)> = scores.iter().cloned().enumerate().collect();
    ranking.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let ranked: Vec<Value> = ranking.iter().map(|(i, s)| json!({"option": name(&options[*i], *i), "score": (s * 1000.0).round() / 1000.0, "by_criterion": detail[*i]})).collect();
    let margin = if ranking.len() > 1 { ranking[0].1 - ranking[1].1 } else { 1.0 };
    Ok(json!({"best": ranked[0]["option"], "ranking": ranked, "margin": (margin * 1000.0).round() / 1000.0,
              "close_call": margin < 0.05, "missing_values": missing,
              "method": "min-max normalised scores per criterion, weighted sum (weights normalised to 1)"}))
}

fn holds(cond: &Value, facts: &Map<String, Value>) -> Option<bool> {
    let f = facts.get(cond["fact"].as_str()?)?;
    let v = &cond["value"];
    let op = cond["op"].as_str().unwrap_or("==");
    Some(match op {
        "==" => f == v || as_f(f).zip(as_f(v)).is_some_and(|(a, b)| a == b),
        "!=" => !(f == v || as_f(f).zip(as_f(v)).is_some_and(|(a, b)| a == b)),
        ">" | ">=" | "<" | "<=" => {
            let (a, b) = (as_f(f)?, as_f(v)?);
            match op { ">" => a > b, ">=" => a >= b, "<" => a < b, _ => a <= b }
        }
        "in" => v.as_array()?.contains(f),
        "contains" => match f {
            Value::String(s) => s.to_lowercase().contains(&v.as_str()?.to_lowercase()),
            Value::Array(a) => a.contains(v),
            _ => false,
        },
        "exists" => true,
        _ => return None,
    })
}

/// Forward chaining: apply rules until nothing changes (at most 50 rounds).
pub fn rules(input: &Value) -> Result {
    let mut facts = input["facts"].as_object().cloned().unwrap_or_default();
    let rules = input["rules"].as_array().ok_or_else(|| acp::Error { code: "INVALID_INPUT", message: "'rules' must be an array".into() })?;
    let mut fired = Vec::new();
    let mut done = vec![false; rules.len()];
    for _round in 0..50 {
        let mut changed = false;
        for (i, r) in rules.iter().enumerate() {
            if done[i] {
                continue;
            }
            let conds: Vec<Value> = match &r["if"] {
                Value::Array(a) => a.clone(),
                Value::Object(_) => vec![r["if"].clone()],
                _ => vec![],
            };
            let any = r["match"].as_str() == Some("any");
            let results: Vec<Option<bool>> = conds.iter().map(|c| holds(c, &facts)).collect();
            let ok = if any { results.iter().any(|x| *x == Some(true)) } else { !results.is_empty() && results.iter().all(|x| *x == Some(true)) };
            if ok {
                done[i] = true;
                for (k, v) in r["then"].as_object().into_iter().flatten() {
                    if facts.get(k) != Some(v) {
                        facts.insert(k.clone(), v.clone());
                        changed = true;
                    }
                }
                fired.push(json!({"rule": r["name"].as_str().map(String::from).unwrap_or(format!("rule {}", i + 1)), "then": r["then"]}));
            }
        }
        if !changed {
            break;
        }
    }
    Ok(json!({"facts": facts, "fired": fired, "not_fired": rules.iter().enumerate().filter(|(i, _)| !done[*i]).map(|(i, r)| r["name"].as_str().map(String::from).unwrap_or(format!("rule {}", i + 1))).collect::<Vec<_>>()}))
}

pub fn compare(input: &Value) -> Result {
    let (a, b) = (input["a"].as_object(), input["b"].as_object());
    let (Some(a), Some(b)) = (a, b) else { return invalid("'a' and 'b' must be objects") };
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut fields = Map::new();
    let (mut same, mut diff) = (0, 0);
    for k in keys {
        let (x, y) = (a.get(k), b.get(k));
        let entry = match (x, y) {
            (Some(x), Some(y)) if x == y => {
                same += 1;
                json!({"status": "same", "value": x})
            }
            (Some(x), Some(y)) => {
                diff += 1;
                let delta = as_f(x).zip(as_f(y)).map(|(p, q)| json!({"difference": q - p, "percent": if p != 0.0 { Some(((q - p) / p * 1000.0).round() / 10.0) } else { None }}));
                json!({"status": "different", "a": x, "b": y, "numeric": delta})
            }
            (Some(x), None) => json!({"status": "only_a", "a": x}),
            (None, Some(y)) => json!({"status": "only_b", "b": y}),
            _ => continue,
        };
        fields.insert(k.clone(), entry);
    }
    Ok(json!({"same": same, "different": diff, "fields": fields}))
}

struct Reason;

impl Component for Reason {
    fn id(&self) -> &str {
        "reason"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["reason.decide", "reason.rules", "reason.compare"]
    }
    fn invoke(&mut self, cap: &str, input: &Value, _core: &mut Core) -> Result {
        match cap {
            "reason.decide" => decide(input),
            "reason.rules" => rules(input),
            _ => compare(input),
        }
    }
}

fn main() {
    acp::serve(Reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_matrix() {
        let r = decide(&json!({
            "options": [{"name": "A", "values": {"price": 1200, "area": 220, "deed": "livret"}},
                        {"name": "B", "values": {"price": 900, "area": 150, "deed": "arfi"}},
                        {"name": "C", "values": {"price": 1500, "area": 300, "deed": "livret"}}],
            "criteria": [{"name": "price", "weight": 2, "goal": "min"}, {"name": "area", "weight": 1, "goal": "max"},
                         {"name": "deed", "weight": 1, "goal": "match", "target": "livret"}]})).unwrap();
        assert_eq!(r["best"], "A");
        assert_eq!(r["ranking"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn forward_chaining() {
        let r = rules(&json!({"facts": {"budget": 1000, "type": "villa"},
            "rules": [{"name": "too expensive", "if": [{"fact": "price", "op": ">", "value": 1100}], "then": {"fit": false}},
                      {"name": "price known", "if": {"fact": "type", "op": "==", "value": "villa"}, "then": {"price": 1500}}]})).unwrap();
        assert_eq!(r["facts"]["fit"], false);
        assert_eq!(r["fired"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn record_comparison() {
        let r = compare(&json!({"a": {"price": 1000, "city": "Oran"}, "b": {"price": 1200, "city": "Oran", "deed": "x"}})).unwrap();
        assert_eq!(r["fields"]["price"]["numeric"]["percent"], 20.0);
        assert_eq!(r["fields"]["deed"]["status"], "only_b");
        assert_eq!(r["same"], 1);
    }
}
