//! Output parity with the JavaScript rule engine (listing-rules 1.1.0).
//!
//! - `edge_reference.jsonl` (in git): hand-written edge cases, references written by
//!   `node tools/reference.mjs <listing-rules 1.1.0> tests/edge_texts.jsonl tests/edge_reference.jsonl`.
//! - `AURIOUN_RULES_PARITY` (optional): a larger local reference file built the same way from
//!   private listing texts (see training/rules_parity_corpus.py); skipped when unset/missing.

use listing_rules::Rules;
use serde_json::Value;
use std::path::PathBuf;

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

/// Fields where 2.11.0 deliberately differs from the 1.1.0 JavaScript reference.
/// "ارض قرار استفادة": the JS engine matched the un-normalised ة spelling and found no
/// deed; 2.11.0 reads the decision attribution the words state. Every other field of the
/// text stays identical.
const KNOWN_DIVERGENCES: &[(&str, &str, &str)] = &[("ارض قرار استفادة", "deed_type", "decision_attribution")];

fn check(path: &PathBuf) -> (usize, Vec<String>) {
    let rules = Rules::new();
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut n = 0;
    let mut bad = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let row: Value = serde_json::from_str(line).unwrap();
        let input = row["text"].as_str().unwrap();
        let got = rules.extract(input).to_json();
        n += 1;
        for (k, want) in row["out"].as_object().unwrap() {
            if !same(&got[k], want) {
                let known = KNOWN_DIVERGENCES
                    .iter()
                    .any(|(t, f, v)| *t == input && *f == k.as_str() && got[k.as_str()].as_str() == Some(*v));
                if known {
                    continue;
                }
                bad.push(format!("{k}: native {} vs js {}  <- {:?}", got[k], want, input.chars().take(80).collect::<String>()));
            }
        }
    }
    (n, bad)
}

#[test]
fn edge_cases_match_javascript() {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/edge_reference.jsonl");
    let (n, bad) = check(&p);
    assert!(bad.is_empty(), "{} of {n} texts differ:\n{}", bad.len(), bad.join("\n"));
    eprintln!("edge cases: {n} texts, all fields identical");
}

#[test]
fn local_corpus_matches_javascript() {
    let Some(p) = std::env::var_os("AURIOUN_RULES_PARITY").map(PathBuf::from).filter(|p| p.exists()) else {
        eprintln!("skipped: set AURIOUN_RULES_PARITY to a reference file (tools/reference.mjs)");
        return;
    };
    let (n, bad) = check(&p);
    let shown: Vec<&String> = bad.iter().take(25).collect();
    assert!(bad.is_empty(), "{} field differences over {n} texts, e.g.:\n{}", bad.len(), shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
    eprintln!("local corpus: {n} texts, all fields identical");
}
