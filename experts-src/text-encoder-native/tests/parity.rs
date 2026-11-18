//! Native encoder vs the Python reference (training/aurioun_encoder.py + torch):
//! identical token ids, near-identical embeddings and intent probabilities.
//!
//! The model weights (121 MB) and the fixture (texts sampled from private training data)
//! are not in git; `training/train_intents.py` writes both. Without them the tests are
//! skipped with a message rather than failed.

use aurioun_kernels::Level;
use serde_json::Value;
use std::path::PathBuf;
use text_encoder::Encoder;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn fixture() -> Option<Vec<Value>> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("parity.jsonl");
    let Ok(t) = std::fs::read_to_string(&p) else {
        eprintln!("skipped: {} not found (run training/train_intents.py)", p.display());
        return None;
    };
    Some(t.lines().filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect())
}

fn model() -> Option<Encoder> {
    let dir = root().join("experts/text-encoder/1.0.0/model");
    if !dir.join("weights.bin").exists() {
        eprintln!("skipped: {} has no weights.bin (run training/train_intents.py)", dir.display());
        return None;
    }
    Some(Encoder::load(&dir).expect("load model"))
}

fn cos(a: &[f32], b: &[f32]) -> f32 {
    let d: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    d / (a.iter().map(|x| x * x).sum::<f32>().sqrt() * b.iter().map(|x| x * x).sum::<f32>().sqrt()).max(1e-12)
}

#[test]
fn token_ids_match_reference() {
    let (Some(m), Some(rows)) = (model(), fixture()) else { return };
    let mut bad = Vec::new();
    for row in rows {
        let text = row["text"].as_str().unwrap();
        let want: Vec<u32> = row["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect();
        if m.tokenizer.encode(text, m.max_tokens) != want {
            bad.push(text.chars().take(50).collect::<String>());
        }
    }
    assert!(bad.is_empty(), "{} texts tokenise differently, e.g. {:?}", bad.len(), &bad[..bad.len().min(3)]);
}

#[test]
fn embeddings_and_intents_match_reference() {
    let (Some(mut m), Some(rows)) = (model(), fixture()) else { return };
    let mut levels = vec![Level::Baseline];
    if std::is_x86_feature_detected!("avx") {
        levels.push(Level::Avx);
    }
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
        levels.push(Level::Avx2Fma);
    }
    for level in levels {
        m.level = level;
        let (mut worst_cos, mut worst_p, mut flips) = (1f32, 0f32, 0);
        for row in &rows {
            let text = row["text"].as_str().unwrap();
            let want: Vec<f32> = row["embedding"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
            let got = m.embed_raw(text);
            worst_cos = worst_cos.min(cos(&got, &want));
            let p = m.intent_from_embedding(&m.embed(text)).unwrap();
            let labels = &m.intents.as_ref().unwrap().labels;
            let want_p: Vec<f32> = row["intent_probs"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
            for (label, pv) in &p.ranked {
                let i = labels.iter().position(|l| l == label).unwrap();
                worst_p = worst_p.max((pv - want_p[i]).abs());
            }
            let want_top = want_p.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
            if labels[want_top] != p.label {
                flips += 1;
            }
        }
        eprintln!("kernels {}: {} texts, min cosine {worst_cos:.6}, max |dp| {worst_p:.2e}, intent flips {flips}", level.name(), rows.len());
        assert!(worst_cos > 0.9999, "{}: min cosine {worst_cos}", level.name());
        assert!(worst_p < 1e-3, "{}: max probability difference {worst_p}", level.name());
        assert_eq!(flips, 0, "{}: intent decisions differ", level.name());
    }
}

#[test]
fn cross_lingual_meaning_is_preserved() {
    // The same request in three languages must be closer to each other than to an
    // unrelated request in the same language.
    let Some(m) = model() else { return };
    let same = [
        "أبحث عن شقة للإيجار قريبة من الجامعة",
        "Je cherche un appartement à louer près de l'université",
        "I am looking for an apartment to rent near the university",
    ];
    let other = ["ما هو الطقس غداً؟", "Quel temps fera-t-il demain ?", "What will the weather be tomorrow?"];
    let e: Vec<Vec<f32>> = same.iter().map(|t| m.embed(t)).collect();
    let o: Vec<Vec<f32>> = other.iter().map(|t| m.embed(t)).collect();
    for i in 0..3 {
        for j in 0..3 {
            if i != j {
                assert!(cos(&e[i], &e[j]) > cos(&e[i], &o[i]) + 0.2, "{} vs {}", same[i], same[j]);
            }
        }
    }
}
