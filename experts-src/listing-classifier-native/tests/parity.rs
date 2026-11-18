//! Native vs reference parity on 433 texts (test set, locked benchmark, edge cases).
//! Reference: scikit-learn features + PyTorch forward pass (training/export_listing_classifier.py).

use listing_classifier::kernels::Level;
use listing_classifier::Classifier;
use serde_json::Value;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn fixture() -> Vec<Value> {
    // AURIOUN_PARITY_FIXTURE / AURIOUN_PARITY_MODEL let the same check run on a new version.
    let path = std::env::var_os("AURIOUN_PARITY_FIXTURE").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("parity.jsonl"));
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn model() -> Classifier {
    let dir = std::env::var_os("AURIOUN_PARITY_MODEL").map(PathBuf::from).unwrap_or_else(|| root().join("experts/listing-classifier/2.0.0/model"));
    Classifier::load(&dir).expect("load model")
}

#[test]
fn features_match_scikit_learn() {
    let m = model();
    let mut worst = 0f32;
    let mut index_mismatch = Vec::new();
    for row in fixture() {
        let text = row["text"].as_str().unwrap();
        let got = m.featurizer.transform(text);
        let want_idx: Vec<u32> = row["features"]["idx"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect();
        let want_val: Vec<f32> = row["features"]["val"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
        let got_idx: Vec<u32> = got.iter().map(|g| g.0).collect();
        if got_idx != want_idx {
            index_mismatch.push(text.chars().take(60).collect::<String>());
            continue;
        }
        for (g, w) in got.iter().zip(&want_val) {
            worst = worst.max((g.1 - w).abs());
        }
    }
    assert!(index_mismatch.is_empty(), "feature indices differ for {} texts, e.g. {:?}", index_mismatch.len(), &index_mismatch[..index_mismatch.len().min(3)]);
    assert!(worst < 1e-5, "largest feature difference {worst}");
}

#[test]
fn probabilities_match_pytorch() {
    let mut m = model();
    // Every kernel level this CPU can run: SSE2 (all x86-64), AVX (Sandy Bridge and later),
    // AVX2+FMA (Haswell and later).
    let mut levels = vec![Level::Baseline];
    if std::is_x86_feature_detected!("avx") {
        levels.push(Level::Avx);
    }
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
        levels.push(Level::Avx2Fma);
    }
    for level in levels {
        m.level = level;
        let mut worst = 0f32;
        let mut argmax_diff = 0;
        let rows = fixture();
        for row in &rows {
            let p = m.predict(row["text"].as_str().unwrap());
            for (t, probs) in m.tasks.iter().zip(&p.probs) {
                let want: Vec<f32> = row["probs"][&t.name].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
                for (a, b) in probs.iter().zip(&want) {
                    worst = worst.max((a - b).abs());
                }
                let am = |v: &[f32]| v.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
                if am(probs) != am(&want) {
                    argmax_diff += 1;
                }
            }
        }
        assert_eq!(argmax_diff, 0, "{}: {argmax_diff} predictions differ from PyTorch", level.name());
        assert!(worst < 1e-4, "{}: largest probability difference {worst}", level.name());
        eprintln!("kernels {}: {} texts, max |p - p_ref| = {worst:.2e}", level.name(), rows.len());
    }
}

#[test]
fn batched_equals_single() {
    let m = model();
    let rows = fixture();
    let texts: Vec<&str> = rows.iter().map(|r| r["text"].as_str().unwrap()).collect();
    let batched = m.predict_batch(&texts);
    assert_eq!(batched.len(), texts.len());
    for (t, b) in texts.iter().zip(&batched) {
        let s = m.predict(t);
        for (x, y) in s.probs.iter().flatten().zip(b.probs.iter().flatten()) {
            assert!((x - y).abs() < 1e-6, "{t}");
        }
    }
    assert!(m.predict_batch(&[]).is_empty());
}

#[test]
fn rejects_damaged_model_files() {
    let dir = std::env::temp_dir().join(format!("aurioun-damaged-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = root().join("experts/listing-classifier/2.0.0/model");
    std::fs::copy(src.join("model.json"), dir.join("model.json")).unwrap();
    let w = std::fs::read(src.join("weights.bin")).unwrap();
    std::fs::write(dir.join("weights.bin"), &w[..w.len() - 4]).unwrap(); // truncated
    let e = Classifier::load(&dir).err().expect("must refuse a truncated weights file");
    assert!(e.contains("bytes"), "{e}");
    std::fs::remove_file(dir.join("weights.bin")).unwrap();
    assert!(Classifier::load(&dir).is_err());
    let _ = std::fs::remove_dir_all(dir);
}
