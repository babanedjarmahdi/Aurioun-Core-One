//! In-process encoder benchmark: milliseconds per sentence by length and kernel level.
//!   cargo run --release -p text-encoder-native --example encoder_bench [model dir] [repeats]
//! AURIOUN_THREADS=n sets the number of worker threads (default: the encoder's choice).

use aurioun_kernels::Level;
use std::time::Instant;
use text_encoder::Encoder;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).cloned().unwrap_or_else(|| "experts/text-encoder/1.1.0/model".into());
    let reps: usize = args.get(2).and_then(|r| r.parse().ok()).unwrap_or(30);
    let mut m = Encoder::load(std::path::Path::new(&dir)).expect("load");
    let texts = [
        "سلام عليكم",
        "Je cherche une villa à Alger avec garage",
        "فيلا للبيع R+1 مساحة 300م في بئر الجير عقد موثق السعر 4 ملايير قابل للتفاوض",
        "Vends appartement F4 120 m² à Oran, livret foncier, 3ème étage, ascenseur, proche de toutes commodités, prix 2000 millions à débattre, contactez-nous",
        "منزل للبيع في غرداية حي البهجة مساحة 240 متر مربع طابقين ارضي و اول فيه 5 غرف ومطبخ وحمامين وحوش واسع وكراج للسيارة دفتر عقاري السعر 3 مليار قابل للتفاوض الاتصال على الرقم 0550112233 من فضلك بدون وسطاء",
    ];
    let mut levels = vec![Level::Baseline];
    if std::is_x86_feature_detected!("avx") {
        levels.push(Level::Avx);
    }
    if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
        levels.push(Level::Avx2Fma);
    }
    for level in levels {
        m.level = level;
        let mut line = format!("{:9}", level.name());
        for t in &texts {
            let n = m.tokenizer.encode(t, m.max_tokens).len();
            m.embed(t); // warm
            let t0 = Instant::now();
            for _ in 0..reps {
                std::hint::black_box(m.embed(t));
            }
            line += &format!("  {n:3} tok {:7.2} ms", t0.elapsed().as_secs_f64() * 1e3 / reps as f64);
        }
        println!("{line}");
    }
}
