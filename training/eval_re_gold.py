"""Score the listing readers on RE-Gold (real Google Earth placemarks, labelled by hand).

    python training/eval_re_gold.py [--bin-dir target/release]

Data (local only, git-ignored, contains names and phone numbers):
  training/data/re-gold/candidates.jsonl   texts, placemark names, which training sets saw them
  training/data/re-gold/labels_*.txt       id|type|tx|deed|area|area_src|price_M|ppm|ambiguous
  training/data/re-gold/holdout_*           --set holdout: 100 more, labelled blind on 2026-11-25
Each metric is reported for all records and for the records no training set has seen.
Ambiguous fields (last column) and unclear types ("?", "-") are left out of that field's score.
"""

import argparse
import collections
import glob
import json
import os
import subprocess
import sys

TX = {"0": "متوفر", "1": "مبادلة", "r": "للإيجار"}


def load(root, prefix=""):
    """prefix "" = RE-Gold v0 (candidates.jsonl, labels_*.txt); "holdout_" = the 100 unseen records."""
    rows = {r["id"]: r for r in (json.loads(l) for l in open(os.path.join(root, f"{prefix}candidates.jsonl"), encoding="utf-8"))}
    for p in sorted(glob.glob(os.path.join(root, f"{prefix}labels_*.txt"))):
        for line in open(p, encoding="utf-8"):
            if not line.strip() or line.startswith("#"):
                continue
            i, typ, tx, deed, area, src, price, ppm, amb = (line.rstrip("\n").split("|") + [""] * 9)[:9]
            num = lambda v: float(v) if v else None
            rows[i]["gold"] = {"property_type": None if typ in ("?", "-") else typ, "status": TX[tx], "deed_type": deed,
                               "area_m2": num(area), "area_src": src, "price_in_million": num(price), "price_per_meter": num(ppm),
                               "ambiguous": set(a for a in amb.split(",") if a), "not_listing": typ == "-"}
    return [r for r in rows.values() if "gold" in r]


def acp(exe, cwd, cap, texts, key, titles=None):
    env = dict(os.environ, AURIOUN_MODEL_DIR=os.path.join(cwd, "model"))
    inp = {"texts": texts, **({"titles": titles} if titles is not None else {})}
    req = json.dumps({"id": 1, "op": "invoke", "capability": cap, "input": inp}, ensure_ascii=False)
    r = subprocess.run([exe], input=(req + "\n").encode("utf-8"), capture_output=True, env=env, cwd=cwd, check=True)
    return json.loads(r.stdout.decode("utf-8").splitlines()[0])["result"][key]


AREA_SOURCES = ("t",)  # with --titles: ("t", "n"), the areas found only in the title count too


def score(rows, preds, field, amb_key, tol=0.0):
    pairs = [(r["gold"][field], p) for r, p in zip(rows, preds) if amb_key not in r["gold"]["ambiguous"] and not r["gold"]["not_listing"]]
    if field in ("area_m2",):
        pairs = [(g, p) for (g, p), r in zip(pairs, [r for r in rows if amb_key not in r["gold"]["ambiguous"] and not r["gold"]["not_listing"]])
                 if r["gold"]["area_src"] in AREA_SOURCES]
    if field in ("area_m2", "price_in_million", "price_per_meter"):
        present = [(g, p) for g, p in pairs if g is not None]
        ok = sum(1 for g, p in present if p is not None and abs(g - float(p)) <= tol + 1e-9)
        missing = sum(1 for g, p in present if p is None)
        invented = sum(1 for g, p in pairs if g is None and p is not None)
        return f"exact {ok}/{len(present)}  missing {missing}  wrong {len(present) - ok - missing}  invented {invented}"
    pairs = [(g, p) for g, p in pairs if g is not None]
    acc = sum(g == p for g, p in pairs) / max(1, len(pairs))
    labels = sorted({g for g, _ in pairs})
    f1 = []
    for l in labels:
        tp = sum(g == l and p == l for g, p in pairs); fp = sum(g != l and p == l for g, p in pairs); fn = sum(g == l and p != l for g, p in pairs)
        pr = tp / (tp + fp) if tp + fp else 0; rc = tp / (tp + fn) if tp + fn else 0
        f1.append(2 * pr * rc / (pr + rc) if pr + rc else 0)
    return f"acc {acc:.3f}  macroF1 {sum(f1) / max(1, len(f1)):.2f}  n={len(pairs)}"


def type_groups(path="lexicon/real-estate/property-types.json"):
    """label -> set of groups (a composite belongs to the group of every part)."""
    lx = json.load(open(path, encoding="utf-8"))
    by_id = {t["id"]: t for t in lx["types"]}
    groups = {t["label"]: {t["group"]} for t in lx["types"]}
    for c in lx["composites"]:
        groups[c["label"]] = {by_id[p]["group"] for p in c["parts"]}
    return groups


def grouped(rows, preds, groups):
    pairs = [(r["gold"]["property_type"], p) for r, p in zip(rows, preds)
             if r["gold"]["property_type"] and "type" not in r["gold"]["ambiguous"]]
    ok = sum(1 for g, p in pairs if p in groups and groups.get(g, set()) & groups[p])
    return f"group acc {ok / max(1, len(pairs)):.3f}  n={len(pairs)}"


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin-dir", default="target/release")
    ap.add_argument("--data", default="training/data/re-gold")
    ap.add_argument("--rules", default="2.3.0")
    ap.add_argument("--titles", action="store_true", help="send the placemark names as titles (2.5.0+) and score areas found only in the title too")
    ap.add_argument("--set", default="gold", choices=["gold", "holdout"], help="holdout: 100 records never seen while writing the lexicon (2026-11-25)")
    a = ap.parse_args()
    rows = load(a.data, "holdout_" if a.set == "holdout" else "")
    groups = type_groups()
    texts = [r["text"] for r in rows]
    readers = {}
    for ver in ("2.0.0", "2.1.1"):
        d = os.path.abspath(f"experts/listing-classifier/{ver}")
        p = acp(os.path.abspath(f"{a.bin_dir}/listing-classifier.exe"), d, "listing.classify", texts, "predictions")
        readers[f"classifier {ver}"] = [{k: x[k]["label"] for k in ("property_type", "status", "deed_type")} for x in p]
    d = os.path.abspath(f"experts/listing-rules/{a.rules}")
    if a.titles:
        global AREA_SOURCES
        AREA_SOURCES = ("t", "n")
    titles = [r.get("name") or None for r in rows] if a.titles else None
    readers[f"rules {a.rules}"] = acp(os.path.abspath(f"{a.bin_dir}/listing-rules.exe"), d, "listing.extract", texts, "extractions", titles)
    subsets = {"all": [True] * len(rows), "never in training": [not r.get("in_training", False) for r in rows]}
    print(f"RE-Gold: {len(rows)} records ({sum(subsets['never in training'])} never in any training set)")
    for sname, mask in subsets.items():
        sel = [i for i, m in enumerate(mask) if m]
        R = [rows[i] for i in sel]
        print(f"\n== {sname}: n={len(R)}")
        for name, preds in readers.items():
            P = [preds[i] for i in sel]
            print(f"  {name}")
            for f, k in (("property_type", "type"), ("status", "tx"), ("deed_type", "deed")):
                print(f"    {f:18s} {score(R, [p.get(f) for p in P], f, k)}")
            print(f"    {'type (grouped)':18s} {grouped(R, [p.get('property_type') for p in P], groups)}")
            if name.startswith("rules"):
                for f, k, tol in (("area_m2", "area", 1.0), ("price_in_million", "price", 0.0), ("price_per_meter", "ppm", 0.0)):
                    print(f"    {f:18s} {score(R, [p.get(f) for p in P], f, k, tol)}")
    # confusion of the rule reader's property type
    conf = collections.Counter((r["gold"]["property_type"], p.get("property_type")) for r, p in zip(rows, readers[f"rules {a.rules}"])
                               if r["gold"]["property_type"] and "type" not in r["gold"]["ambiguous"] and r["gold"]["property_type"] != p.get("property_type"))
    print("\nrules 2.2.0 type errors (gold -> predicted):", dict(conf.most_common(12)))


if __name__ == "__main__":
    main()
