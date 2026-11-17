//! In-process timing split (featurise vs network), no process boundary.
//!     cargo run --release -p listing-classifier-native --example bench -- experts/listing-classifier/2.0.0/model

use listing_classifier::Classifier;
use std::time::Instant;

const TEXTS: &[&str] = &[
    "فيلا فخمة للبيع في حي البهجة 240 متر مربع دفتر عقاري طالب 3 مليار هاتف 0550112233",
    "قطعة أرض صالحة للبناء مساحتها 300م عقد موثق",
    "شقة F4 للكراء بوسط المدينة 120م² هاتف 0770123456",
    "محل تجاري للبيع مساحة 45م بواجهة على الشارع الرئيسي",
    "كركاس طابقين في التوزوز 160متر شهادة حيازة",
    "Appartement F3 à louer centre ville 80m2",
    "مزرعة نخيل 2 هكتار مع بئر للمبادلة",
    "منزل حوش 4 غرف 130م عقد مسجل طالب 650 مليون",
];

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "experts/listing-classifier/2.0.0/model".into());
    let t0 = Instant::now();
    let m = Classifier::load(dir.as_ref()).expect("load");
    println!("load_ms {:.1}  kernels {}", t0.elapsed().as_secs_f64() * 1e3, m.level.name());
    let n = 4000;
    let feats: Vec<_> = TEXTS.iter().map(|t| m.featurizer.transform(t)).collect();
    let nnz: usize = feats.iter().map(|f| f.len()).sum::<usize>() / feats.len();

    let t = Instant::now();
    for i in 0..n {
        std::hint::black_box(m.featurizer.transform(TEXTS[i % TEXTS.len()]));
    }
    let feat_us = t.elapsed().as_secs_f64() * 1e6 / n as f64;

    let t = Instant::now();
    for i in 0..n {
        std::hint::black_box(m.forward(&feats[i % feats.len()]));
    }
    let fwd_us = t.elapsed().as_secs_f64() * 1e6 / n as f64;

    let batch: Vec<&str> = TEXTS.iter().cycle().take(32).copied().collect();
    let t = Instant::now();
    let reps = n / 32;
    for _ in 0..reps {
        std::hint::black_box(m.predict_batch(&batch));
    }
    let batch_us = t.elapsed().as_secs_f64() * 1e6 / (reps * 32) as f64;
    println!("avg nonzeros {nnz}; featurise {feat_us:.1} us/text; network (single) {fwd_us:.1} us/text; predict_batch(32) {batch_us:.1} us/text");

    // Per-kernel cost for one text's worth of work (hidden = 512, 3 blocks).
    use listing_classifier::kernels;
    let h = 512;
    let w: Vec<f32> = (0..h * h).map(|i| ((i % 97) as f32 - 48.0) * 1e-3).collect();
    let b = vec![0.01f32; h];
    let x: Vec<f32> = (0..h).map(|i| ((i % 13) as f32 - 6.0) * 0.1).collect();
    let mut y = vec![0f32; h];
    let time = |label: &str, reps: usize, f: &mut dyn FnMut()| {
        let t = Instant::now();
        for _ in 0..reps {
            f();
        }
        println!("  {label:<34} {:>8.1} us", t.elapsed().as_secs_f64() * 1e6 / reps as f64);
    };
    time("6 x matvec 512x512 (one text)", 300, &mut || {
        for _ in 0..6 {
            kernels::matvec(m.level, &w, &b, &x, &mut y);
        }
        std::hint::black_box(&y);
    });
    let mut g = x.clone();
    time("3 x gelu(512) (one text)", 3000, &mut || {
        for _ in 0..3 {
            g.copy_from_slice(&x);
            kernels::gelu(&mut g);
        }
        std::hint::black_box(&g);
    });
    time("4 x layer_norm(512) (one text)", 3000, &mut || {
        for _ in 0..4 {
            kernels::layer_norm(&x, &b, &b, 1e-5, &mut y);
        }
        std::hint::black_box(&y);
    });
    time("108 x axpy(512) (sparse stem)", 3000, &mut || {
        for _ in 0..108 {
            kernels::axpy(m.level, &mut y, 0.5, &x);
        }
        std::hint::black_box(&y);
    });
}
