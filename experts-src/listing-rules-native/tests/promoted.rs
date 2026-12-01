//! Regression runner for promoted feedback packages.
//!
//! When `AURIOUN_PACKAGE_DIR` and `AURIOUN_REGRESSION_FILE` are set, loads `Rules` from
//! `<AURIOUN_PACKAGE_DIR>/model` and checks every case in `AURIOUN_REGRESSION_FILE`
//! (both promoted cases and paired unchanged baseline cases).

use listing_rules::Rules;
use serde_json::Value;
use std::path::PathBuf;

fn load_package_rules(pkg_dir: &PathBuf) -> Rules {
    let model = pkg_dir.join("model");
    let rules = match std::fs::read_to_string(model.join("places.json")) {
        Ok(p) => Rules::with_places(&p).expect("valid places.json"),
        Err(_) => Rules::new(),
    };
    let rules = match (
        std::fs::read_to_string(model.join("property-types.json")),
        std::fs::read_to_string(model.join("prices.json")),
    ) {
        (Ok(t), Ok(p)) => rules.with_lexicon(&t, &p).expect("valid lexicon"),
        _ => rules,
    };
    match std::fs::read_to_string(model.join("promoted-corrections.json")) {
        Ok(j) => rules.with_promoted(&j).expect("valid promoted-corrections.json"),
        Err(_) => rules,
    }
}

fn same_val(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

#[test]
fn promoted_regression_cases() {
    let Some(pkg) = std::env::var_os("AURIOUN_PACKAGE_DIR").map(PathBuf::from) else {
        eprintln!("skipped: set AURIOUN_PACKAGE_DIR and AURIOUN_REGRESSION_FILE to run promoted regression");
        return;
    };
    let Some(reg) = std::env::var_os("AURIOUN_REGRESSION_FILE").map(PathBuf::from) else {
        eprintln!("skipped: set AURIOUN_REGRESSION_FILE to run promoted regression");
        return;
    };
    let rules = load_package_rules(&pkg);
    let content = std::fs::read_to_string(&reg).unwrap_or_else(|e| panic!("{}: {e}", reg.display()));
    let mut failures = Vec::new();
    let mut count = 0usize;
    for line in content.lines().filter(|l| !l.trim().is_empty()) {
        let row: Value = serde_json::from_str(line).unwrap();
        let text = row["text"].as_str().unwrap();
        let got = rules.extract(text).to_json();
        count += 1;
        for (field, want) in row["expected"].as_object().unwrap() {
            if !same_val(&got[field], want) {
                failures.push(format!(
                    "[{}] {field}: got {} != want {} <- {:?}",
                    row["kind"].as_str().unwrap_or("case"),
                    got[field],
                    want,
                    text
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} regression failure(s) across {count} cases in {}:\n{}",
        failures.len(),
        pkg.display(),
        failures.join("\n")
    );
}
