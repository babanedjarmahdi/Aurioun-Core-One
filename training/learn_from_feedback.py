"""Turn people's corrections of the listing readers into evaluation and training data.

    python training/learn_from_feedback.py [--feedback FILE ...] [--min-per-label 20]

Corrections come from the real-estate Expert's `listing.feedback` (TerraFlow CRM sends one
when a person settles a disagreement between the readers or changes a suggested value
before saving). Default inputs: every `experts/real-estate/feedback.jsonl` and
legacy `feedback/listing-corrections.jsonl` under `data/` and `dist/editions/*/data/`.

Writes (local, git-ignored: the texts hold names and phone numbers):
  training/data/feedback/corrections.jsonl      one record per listing, latest value per field
  training/data/feedback/classifier_train.jsonl rows for the next classifier training
                                                (input_text + targets, ACO labels)
Prints: how the active readers score on the corrected fields, which fields they get
wrong most, and words to consider for lexicon/real-estate/property-types.json where the
rules missed the type. Nothing is retrained or edited automatically: the readers learn
when this data is reviewed and used (lexicon update, classifier retraining).
"""

import argparse
import collections
import glob
import json
import os
import re
import subprocess
import sys

# CRM property types back to ACO's generic label, for corrections that carry no reader label.
CRM_TO_ACO = {"land": "أرض", "house": "منزل", "villa": "فيلا", "apartment": "شقة", "commercial": "محل تجاري", "office": "محل تجاري"}
FIELDS = ("property_type", "deed_type", "status", "area_m2", "price_in_million", "price_per_meter", "location")


def norm(t):
    t = re.sub("[ً-ْـ]", "", t or "")
    t = re.sub("[أإآ]", "ا", t).replace("ة", "ه").replace("ى", "ي")
    return " ".join(re.findall(r"\w+", t.lower()))


def aco_label(c):
    """The ACO label a correction stands for: the chosen option's own label, else the generic one."""
    chosen = c.get("chosen")
    if c.get("field") != "property_type" or not isinstance(chosen, str):
        return chosen, False
    for o in c.get("options") or []:
        if o.get("value") == chosen and o.get("label"):
            return o["label"], False
    return CRM_TO_ACO.get(chosen, chosen), True  # coarse: only the CRM's type is known


def load(paths):
    rows = []
    for p in paths:
        for line in open(p, encoding="utf-8"):
            if line.strip():
                try:
                    rows.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
    rows.sort(key=lambda r: r.get("at", 0))
    merged = {}
    for r in rows:
        key = norm(r.get("text", ""))
        if not key:
            continue
        rec = merged.setdefault(key, {"text": r["text"], "fields": {}, "coarse": [], "reasons": {}, "source": r.get("source"), "at": r.get("at")})
        rec["at"] = r.get("at")
        for c in r.get("corrections") or []:
            f = c.get("field")
            if f not in FIELDS:
                continue
            value, coarse = aco_label(c)
            rec["fields"][f] = value  # latest wins
            rec["reasons"][f] = c.get("reason")
            if coarse and f not in rec["coarse"]:
                rec["coarse"].append(f)
    return list(merged.values())


def read(comp, cap, key, texts):
    d = os.path.abspath(f"experts/{comp}/{open(f'experts/{comp}/ACTIVE').read().strip()}")
    exe = os.path.join(d, "bin", os.listdir(os.path.join(d, "bin"))[0])
    out = []
    for i in range(0, len(texts), 200):
        req = json.dumps({"id": 1, "op": "invoke", "capability": cap, "input": {"texts": texts[i:i + 200]}}, ensure_ascii=False)
        r = subprocess.run([exe], input=(req + "\n").encode("utf-8"), capture_output=True, cwd=d, env=dict(os.environ, AURIOUN_MODEL_DIR=os.path.join(d, "model")), check=True)
        out += json.loads(r.stdout.decode("utf-8").splitlines()[0])["result"][key]
    return out


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--feedback", nargs="*")
    ap.add_argument("--min-per-label", type=int, default=20, help="corrections per label before retraining the classifier is worth it")
    a = ap.parse_args()
    paths = a.feedback or sorted(
        set(
            glob.glob("data/experts/real-estate/feedback.jsonl")
            + glob.glob("dist/editions/*/data/experts/real-estate/feedback.jsonl")
            + glob.glob("data/feedback/listing-corrections.jsonl")
            + glob.glob("dist/editions/*/data/feedback/listing-corrections.jsonl")
        )
    )
    if not paths:
        print("no corrections yet (no feedback/listing-corrections.jsonl found)")
        return
    recs = load(paths)
    print(f"{len(recs)} corrected listings from {len(paths)} file(s): {', '.join(paths)}")
    if not recs:
        return
    os.makedirs("training/data/feedback", exist_ok=True)
    with open("training/data/feedback/corrections.jsonl", "w", encoding="utf-8") as f:
        for r in recs:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")

    # How the active readers do on what people corrected.
    texts = [r["text"] for r in recs]
    rules = read("listing-rules", "listing.extract", "extractions", texts)
    clf = read("listing-classifier", "listing.classify", "predictions", texts)
    score = collections.defaultdict(lambda: collections.Counter())
    for r, x, p in zip(recs, rules, clf):
        for f, gold in r["fields"].items():
            if f in r["coarse"]:
                continue  # only the CRM's coarse type is known: not comparable label by label
            rv = x.get(f)
            ok = (abs(float(rv) - float(gold)) < 1e-6) if isinstance(gold, (int, float)) and rv is not None else rv == gold
            score[f]["n"] += 1
            score[f]["rules ok"] += ok
            if f in ("property_type", "deed_type", "status"):
                score[f]["classifier ok"] += (p.get(f) or {}).get("label") == gold
    print("\nactive readers on the corrected fields (share right):")
    for f, c in score.items():
        line = f"  {f:18s} n={c['n']:4d}  rules {c['rules ok'] / c['n']:.2f}"
        if "classifier ok" in c or f in ("property_type", "deed_type", "status"):
            line += f"  classifier {c['classifier ok'] / c['n']:.2f}"
        print(line)

    # Rows for the next classifier training (only fields with an ACO label).
    n = 0
    per_label = collections.Counter()
    with open("training/data/feedback/classifier_train.jsonl", "w", encoding="utf-8") as f:
        for r in recs:
            targets = {k: r["fields"][k] for k in ("property_type", "status", "deed_type") if k in r["fields"] and k not in r["coarse"]}
            if targets:
                f.write(json.dumps({"input_text": r["text"], "targets": targets, "provenance": f"feedback:{r.get('source')}"}, ensure_ascii=False) + "\n")
                n += 1
                for k, v in targets.items():
                    per_label[(k, v)] += 1
    print(f"\n{n} rows for the classifier in training/data/feedback/classifier_train.jsonl")
    ready = [f"{k}={v} ({c})" for (k, v), c in per_label.items() if c >= a.min_per_label]
    print(f"  labels with at least {a.min_per_label} corrections (worth retraining): {', '.join(ready) or 'none yet'}")

    # Lexicon: where the rules missed the type, words of the text no type variant covers.
    lx = json.load(open("lexicon/real-estate/property-types.json", encoding="utf-8"))
    known = set()
    for t in lx["types"]:
        for v in t.get("variants", []) + t.get("weak_variants", []) + [t["label"]]:
            known.update(norm(v).split())
    candidates = collections.defaultdict(collections.Counter)
    for r, x in zip(recs, rules):
        gold = r["fields"].get("property_type")
        if gold and "property_type" not in r["coarse"] and x.get("property_type") != gold:
            for w in norm(r["text"]).split():
                if len(w) > 2 and not w.isdigit() and w not in known:
                    candidates[gold][w] += 1
    if candidates:
        print("\nwords to consider as variants in lexicon/real-estate/property-types.json (type the rules missed):")
        for gold, words in candidates.items():
            print(f"  {gold}: {', '.join(f'{w} ({c})' for w, c in words.most_common(8))}")


if __name__ == "__main__":
    main()
