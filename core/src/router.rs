//! Routing by meaning.
//!
//! Each capability may declare `routing.examples`: requests it answers, in any language. With
//! a text encoder installed, the Core embeds those examples once (cached on disk, rebuilt
//! when the installed components change) and scores a request against every capability by
//! the best cosine similarity to its examples. Installing an Expert therefore extends what
//! the Core understands without retraining anything, and removing it takes its examples
//! away.
//!
//! The Core holds no domain vocabulary here: everything comes from manifests.

use crate::registry::Entry;
use crate::understand::Route;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// A request is routed by meaning only if its best match scores at least this.
pub const MIN_SCORE: f64 = 0.55;
/// Capabilities within this distance of the best one are routed too (two Experts that
/// answer the same kind of request both get it, as with keywords).
pub const MARGIN: f64 = 0.05;

pub struct Cap {
    pub component: String,
    pub capability: String,
    pub vectors: Vec<Vec<f32>>,
}

pub struct Index {
    pub fingerprint: String,
    pub caps: Vec<Cap>,
}

/// Every usable capability with routing examples: (component, version, capability, examples).
pub fn routable(entries: &[Entry]) -> Vec<(String, String, String, Vec<String>)> {
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| e.usable()) {
        let Some(m) = &e.manifest else { continue };
        for c in &m.capabilities {
            if let Some(r) = c.routing.as_ref().filter(|r| !r.examples.is_empty()) {
                out.push((e.id.clone(), e.active.clone().unwrap_or_default(), c.name.clone(), r.examples.clone()));
            }
        }
    }
    out
}

/// True when some usable capability is declared by examples alone (no keywords). Such a
/// capability is invisible to the intent model and to the prefix rules, so the encoder's
/// embedding is the only layer that can reach it.
pub fn has_examples_only(entries: &[Entry]) -> bool {
    entries
        .iter()
        .filter(|e| e.usable())
        .filter_map(|e| e.manifest.as_ref())
        .flat_map(|m| &m.capabilities)
        .filter_map(|c| c.routing.as_ref())
        .any(|r| !r.examples.is_empty() && r.keywords.is_empty())
}

/// Identifies the set of examples and the encoder that embedded them.
pub fn fingerprint(caps: &[(String, String, String, Vec<String>)], encoder: &str) -> String {
    let mut h = DefaultHasher::new();
    encoder.hash(&mut h);
    caps.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    // both sides are L2-normalised by the encoder
    a.iter().zip(b).map(|(x, y)| (*x as f64) * (*y as f64)).sum()
}

impl Index {
    /// Every capability with its score for the request vector, best first.
    pub fn score(&self, q: &[f32]) -> Vec<(Route, f64)> {
        let mut out: Vec<(Route, f64)> = self
            .caps
            .iter()
            .map(|c| {
                let s = c.vectors.iter().map(|v| cosine(q, v)).fold(f64::NEG_INFINITY, f64::max);
                (Route { component: c.component.clone(), capability: c.capability.clone(), hits: vec![] }, s)
            })
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    pub fn to_json(&self) -> Value {
        json!({"fingerprint": self.fingerprint, "caps": self.caps.iter().map(|c| json!({
            "component": c.component, "capability": c.capability, "vectors": c.vectors})).collect::<Vec<_>>()})
    }

    pub fn from_json(v: &Value) -> Option<Index> {
        let caps = v["caps"]
            .as_array()?
            .iter()
            .map(|c| {
                Some(Cap {
                    component: c["component"].as_str()?.to_string(),
                    capability: c["capability"].as_str()?.to_string(),
                    vectors: c["vectors"].as_array()?.iter().map(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect())).collect::<Option<Vec<Vec<f32>>>>()?,
                })
            })
            .collect::<Option<Vec<Cap>>>()?;
        Some(Index { fingerprint: v["fingerprint"].as_str()?.to_string(), caps })
    }
}

/// The routes to use: the best capability and those within `MARGIN` of it, if the best
/// reaches `MIN_SCORE`.
pub fn select(scored: &[(Route, f64)]) -> Vec<Route> {
    let Some(best) = scored.first().map(|s| s.1) else { return vec![] };
    if best < MIN_SCORE {
        return vec![];
    }
    scored.iter().filter(|(_, s)| *s >= best - MARGIN).map(|(r, _)| r.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    fn index() -> Index {
        Index {
            fingerprint: "x".into(),
            caps: vec![
                Cap { component: "a".into(), capability: "a.do".into(), vectors: vec![unit(&[1.0, 0.0, 0.0]), unit(&[0.9, 0.1, 0.0])] },
                Cap { component: "b".into(), capability: "b.do".into(), vectors: vec![unit(&[0.95, 0.05, 0.0])] },
                Cap { component: "c".into(), capability: "c.do".into(), vectors: vec![unit(&[0.0, 0.0, 1.0])] },
            ],
        }
    }

    #[test]
    fn best_and_near_ties_are_routed() {
        let ix = index();
        let routes = select(&ix.score(&unit(&[1.0, 0.0, 0.0])));
        let names: Vec<&str> = routes.iter().map(|r| r.component.as_str()).collect();
        assert_eq!(names, vec!["a", "b"]);
        assert_eq!(select(&ix.score(&unit(&[0.0, 0.0, 1.0])))[0].component, "c");
        assert!(select(&ix.score(&unit(&[0.0, 1.0, 0.0]))).is_empty(), "nothing close enough");
    }

    #[test]
    fn index_round_trips_through_json() {
        let ix = index();
        let back = Index::from_json(&ix.to_json()).unwrap();
        assert_eq!(back.caps.len(), 3);
        assert_eq!(back.caps[0].vectors, ix.caps[0].vectors);
    }
}
