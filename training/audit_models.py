"""Independent re-measurement of the listing readers (read-only), on subsets that avoid
synthetic and leaked texts.

    python training/audit_models.py --mlm-data <terraflow-mlm/data> --bin-dir <dir with the release binaries>

Subsets: original test set split into authentic vs template-generated texts; locked
benchmark with and without texts identical (or near-identical) to classifier-2.1 training
texts. Classifier versions 2.0.0 and 2.1.1; rule Expert 2.2.0 for fields (area, price, deed,
property type, status). Reports accuracy and macro-F1 per field.
"""

import argparse
import collections
import json
import os
import re
import subprocess
import sys

TEMPLATE = re.compile(r"مساحة\s*\d+\s*م²\s*تقع\s*بـ|تقع بـ .* بلدية")


def norm(t, digits=True):
    t = re.sub("[ً-ْـ]", "", t or "")
    t = re.sub("[أإآ]", "ا", t).replace("ة", "ه").replace("ى", "ي")
    if not digits:
        t = re.sub(r"\d", "0", t)
    return " ".join(re.findall(r"\w+", t.lower()))


def shingles(t):
    t = norm(t, digits=False).replace(" ", "")
    return {t[i:i + 5] for i in range(max(1, len(t) - 4))}


def acp(exe, cwd, cap, texts, model_dir=None, key=None):
    env = dict(os.environ)
    if model_dir:
        env["AURIOUN_MODEL_DIR"] = model_dir
    out = []
    for i in range(0, len(texts), 200):
        req = json.dumps({"id": 1, "op": "invoke", "capability": cap, "input": {"texts": texts[i:i + 200]}}, ensure_ascii=False)
        r = subprocess.run([exe], input=(req + "\n").encode("utf-8"), capture_output=True, env=env, cwd=cwd, check=True)
        res = json.loads(r.stdout.decode("utf-8").splitlines()[0])
        if not res.get("ok"):
            raise RuntimeError(res)
        out.extend(res["result"][key])
    return out


def f1_table(gold, pred):
    labels = sorted({g for g in gold if g is not None})
    acc = sum(g == p for g, p in zip(gold, pred) if g is not None) / max(1, sum(g is not None for g in gold))
    f1s = {}
    for l in labels:
        tp = sum(g == l and p == l for g, p in zip(gold, pred))
        fp = sum(g != l and p == l for g, p in zip(gold, pred) if g is not None)
        fn = sum(g == l and p != l for g, p in zip(gold, pred))
        prec = tp / (tp + fp) if tp + fp else 0.0
        rec = tp / (tp + fn) if tp + fn else 0.0
        f1s[l] = (round(2 * prec * rec / (prec + rec), 2) if prec + rec else 0.0, sum(g == l for g in gold))
    macro = sum(v[0] for v in f1s.values()) / max(1, len(f1s))
    return acc, macro, f1s


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--mlm-data", required=True)
    ap.add_argument("--bin-dir", required=True)
    a = ap.parse_args()
    L = lambda p: [json.loads(l) for l in open(p, encoding="utf-8") if l.strip()]
    T = lambda r: r.get("input_text") or r.get("text") or ""
    test = L(os.path.join(a.mlm_data, "test.jsonl"))
    locked = [r for r in L(os.path.join(a.mlm_data, "locked_independent_benchmark_200.jsonl")) if (r.get("targets") or {}).get("property_type")]
    train21 = L("training/data/listing-splits/candidate_supplement_train.jsonl")
    tr_exact = {norm(T(r)) for r in train21}
    tr_sh = [shingles(T(r)) for r in train21]

    def leaked(t):
        if norm(t) in tr_exact:
            return True
        s = shingles(t)
        return any(len(s & o) / max(1, len(s | o)) >= 0.8 for o in tr_sh if abs(len(o) - len(s)) < 0.4 * len(s))

    subsets = {
        "test: authentic (77)": [r for r in test if not TEMPLATE.search(T(r))],
        "test: template (147)": [r for r in test if TEMPLATE.search(T(r))],
        "locked: all labelled": locked,
        "locked: not in train(2.1)": [r for r in locked if not leaked(T(r))],
    }
    subsets["test: authentic (77)"] = subsets["test: authentic (77)"]
    clf_exe = os.path.join(a.bin_dir, "listing-classifier.exe")
    rules_exe = os.path.join(a.bin_dir, "listing-rules.exe")
    root = os.getcwd()
    for name, rows in subsets.items():
        texts = [T(r) for r in rows]
        gold = {f: [(r.get("targets") or {}).get(f) for r in rows] for f in ("property_type", "status", "deed_type")}
        print(f"\n== {name}: n={len(rows)}")
        for ver in ("2.0.0", "2.1.1"):
            d = os.path.join(root, "experts", "listing-classifier", ver)
            preds = acp(clf_exe, d, "listing.classify", texts, model_dir=os.path.join(d, "model"), key="predictions")
            line = []
            for f in ("property_type", "status", "deed_type"):
                p = [x[f]["label"] for x in preds]
                acc, macro, _ = f1_table(gold[f], p)
                line.append(f"{f} acc {acc:.3f} macroF1 {macro:.2f}")
            print(f"   classifier {ver}: " + " | ".join(line))
        d = os.path.join(root, "experts", "listing-rules", "2.2.0")
        ext = acp(rules_exe, d, "listing.extract", texts, model_dir=os.path.join(d, "model"), key="extractions")
        line = []
        for f in ("property_type", "status", "deed_type"):
            acc, macro, f1s = f1_table(gold[f], [x.get(f) for x in ext])
            line.append(f"{f} acc {acc:.3f} macroF1 {macro:.2f}")
        print("   rules 2.2.0:       " + " | ".join(line))
        # numeric fields with a gold value
        for f, tol in (("area_m2", 0.0), ("price_in_million", 0.0)):
            pairs = [(r["targets"].get(f), x.get(f)) for r, x in zip(rows, ext) if (r.get("targets") or {}).get(f) not in (None, "")]
            if pairs:
                exact = sum(1 for g, p in pairs if p is not None and abs(float(g) - float(p)) <= tol + 1e-9)
                missing = sum(1 for g, p in pairs if p is None)
                print(f"   rules 2.2.0 {f}: exact {exact}/{len(pairs)}, missing {missing}, wrong value {len(pairs) - exact - missing}")
        # per-class F1 for property type, classifier 2.1.1
        d = os.path.join(root, "experts", "listing-classifier", "2.1.1")
        preds = acp(clf_exe, d, "listing.classify", texts, model_dir=os.path.join(d, "model"), key="predictions")
        _, _, f1s = f1_table(gold["property_type"], [x["property_type"]["label"] for x in preds])
        print("   classifier 2.1.1 property_type F1 per class (F1, support):", f1s)


if __name__ == "__main__":
    main()
