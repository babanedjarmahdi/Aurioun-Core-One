"""Data audit for the real-estate listing datasets (read-only).

    python training/audit_data.py --mlm-data <terraflow-mlm/data>

For each file: size, provenance, template share, language mix, label distribution and
label coverage; then exact and near duplicates within and across the training / validation
/ test / locked sets, and conflicting labels for identical texts.
"""

import argparse
import collections
import json
import os
import re
import sys

TEMPLATE = re.compile(r"مساحة\s*\d+\s*م²\s*تقع\s*بـ|تقع بـ .* بلدية")


def norm(t):
    t = re.sub("[ً-ْـ]", "", t or "")
    t = re.sub("[أإآ]", "ا", t).replace("ة", "ه").replace("ى", "ي")
    t = re.sub(r"\d", "0", t.lower())
    return " ".join(re.findall(r"\w+", t))


def shingles(t, n=5):
    t = norm(t).replace(" ", "")
    return {t[i:i + n] for i in range(max(1, len(t) - n + 1))}


def lang(t):
    ar = sum(1 for c in t if "؀" <= c <= "ۿ")
    la = sum(1 for c in t if c.isascii() and c.isalpha())
    if ar + la == 0:
        return "none"
    s = ar / (ar + la)
    return "ar" if s >= 0.85 else "latin" if s <= 0.15 else "mixed"


def text_of(r):
    return r.get("input_text") or r.get("text") or ""


def labels_of(r):
    t = r.get("targets") or r.get("labels") or {}
    return {k: t.get(k) for k in ("property_type", "status", "deed_type") if k in t}


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--mlm-data", required=True)
    a = ap.parse_args()
    sets = {
        "train(mlm)": os.path.join(a.mlm_data, "train.jsonl"), "val(mlm)": os.path.join(a.mlm_data, "val.jsonl"),
        "test(mlm)": os.path.join(a.mlm_data, "test.jsonl"), "locked200": os.path.join(a.mlm_data, "locked_independent_benchmark_200.jsonl"),
        "full_1000": os.path.join(a.mlm_data, "full_1000_cases.jsonl"), "golden45": os.path.join(a.mlm_data, "golden_benchmark.jsonl"),
        "train(2.1)": "training/data/listing-splits/candidate_supplement_train.jsonl", "val(2.1)": "training/data/listing-splits/candidate_supplement_val.jsonl",
        "listings_new": "training/data/listings_new.jsonl",
    }
    data = {k: [json.loads(l) for l in open(p, encoding="utf-8") if l.strip()] for k, p in sets.items() if os.path.exists(p)}

    print("== per file")
    for k, rows in data.items():
        texts = [text_of(r) for r in rows]
        prov = collections.Counter(str(r.get("provenance") or r.get("source") or "-") for r in rows)
        tmpl = sum(bool(TEMPLATE.search(t)) for t in texts)
        langs = collections.Counter(lang(t) for t in texts)
        uniq = len({norm(t) for t in texts})
        print(f"\n{k}: n={len(rows)} unique(normalised)={uniq} template-like={tmpl} languages={dict(langs)}")
        print(f"   provenance={dict(prov.most_common(5))}")
        for field in ("property_type", "status", "deed_type"):
            vals = collections.Counter(str(labels_of(r).get(field)) for r in rows if field in labels_of(r))
            if vals:
                print(f"   {field}: {dict(vals.most_common(10))}  (labelled {sum(v for x, v in vals.items() if x not in ('None', 'null', ''))}/{len(rows)})")
        # label provenance by provenance class (are template rows the 'verified' ones?)
        by = collections.Counter((str(r.get("provenance") or r.get("source") or "-"), bool(TEMPLATE.search(text_of(r)))) for r in rows)
        print(f"   provenance x template-like: {dict(by.most_common(6))}")

    print("\n== conflicting labels for identical normalised texts (within each file)")
    for k, rows in data.items():
        seen = collections.defaultdict(set)
        for r in rows:
            seen[norm(text_of(r))].add(json.dumps(labels_of(r), ensure_ascii=False, sort_keys=True))
        conflicts = sum(1 for v in seen.values() if len(v) > 1)
        print(f"   {k}: {conflicts}")

    print("\n== leakage: evaluation texts that also appear (exact / near, Jaccard >= 0.8 on 5-char shingles) in training")
    pairs = [("test(mlm)", "train(mlm)"), ("locked200", "train(mlm)"), ("test(mlm)", "train(2.1)"), ("locked200", "train(2.1)"),
             ("val(2.1)", "train(2.1)"), ("golden45", "train(2.1)")]
    for ev, tr in pairs:
        if ev not in data or tr not in data:
            continue
        tr_norm = {norm(text_of(r)) for r in data[tr]}
        tr_sh = [shingles(text_of(r)) for r in data[tr]]
        exact = near = 0
        for r in data[ev]:
            t = text_of(r)
            if norm(t) in tr_norm:
                exact += 1
                continue
            s = shingles(t)
            if any(len(s & o) / max(1, len(s | o)) >= 0.8 for o in tr_sh if abs(len(o) - len(s)) < 0.4 * len(s)):
                near += 1
        print(f"   {ev} vs {tr}: exact {exact}, near {near} of {len(data[ev])}")


if __name__ == "__main__":
    main()
