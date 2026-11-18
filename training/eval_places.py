"""Location accuracy of the rule Expert, with and without the 2.1.0 place table, on the
labelled listing sets of terraflow-mlm (targets.wilaya / targets.commune / targets.location).

    python training/eval_places.py --mlm-data <terraflow-mlm/data> [--show 15]

The 1.x engine reports only a location; its wilaya is read from the place table (the place
it names, or the wilaya of that commune) so both engines are compared on the same question.
"""

import argparse
import collections
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..")
EXE = os.path.join(ROOT, "target", "release", "listing-rules.exe" if os.name == "nt" else "listing-rules")
PLACES = os.path.join(ROOT, "experts-src", "listing-rules-native", "assets", "places.json")
SETS = ["locked_independent_benchmark_200.jsonl", "test.jsonl", "full_1000_cases.jsonl"]


def extract(texts, model_dir):
    env = dict(os.environ, AURIOUN_MODEL_DIR=model_dir)
    out = []
    for i in range(0, len(texts), 256):
        req = json.dumps({"id": 1, "op": "invoke", "capability": "listing.extract", "input": {"texts": texts[i:i + 256]}}, ensure_ascii=False)
        r = subprocess.run([EXE], input=(req + "\n").encode("utf-8"), capture_output=True, env=env, check=True)
        out.extend(json.loads(r.stdout.decode("utf-8").splitlines()[0])["result"]["extractions"])
    return out


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--mlm-data", default="E:/New folder (3)/TRF Project/terraflow-mlm/data")
    ap.add_argument("--show", type=int, default=0)
    a = ap.parse_args()
    places = json.load(open(PLACES, encoding="utf-8"))
    wname = {w["code"]: w["name_ar"] for w in places["wilayas"]}
    wilaya_of = {w["name_ar"]: w["name_ar"] for w in places["wilayas"]}
    for c in places["communes"]:
        wilaya_of.setdefault(c["name_ar"], wname[c["wilaya_code"]])
    for n in places["neighborhoods"]:
        wilaya_of.setdefault(n["name_ar"], wname.get(n["wilaya_code"]))
    with_dir = tempfile.mkdtemp()
    with open(os.path.join(with_dir, "places.json"), "w", encoding="utf-8") as f:
        json.dump(places, f, ensure_ascii=False)
    without_dir = tempfile.mkdtemp()
    for name in SETS:
        rows = [json.loads(l) for l in open(os.path.join(a.mlm_data, name), encoding="utf-8") if l.strip()]
        texts = [r.get("input_text") or r.get("text") for r in rows]
        old, new = extract(texts, without_dir), extract(texts, with_dir)
        c = collections.Counter()
        diffs = []
        for r, o, n, t in zip(rows, old, new, texts):
            g = r.get("targets", {})
            if g.get("wilaya"):
                c["wilaya_n"] += 1
                c["wilaya_old"] += wilaya_of.get(o["location"]) == g["wilaya"]
                c["wilaya_new"] += n.get("wilaya") == g["wilaya"]
                c["wilaya_none_new"] += n.get("wilaya") is None
            if g.get("commune"):
                c["commune_n"] += 1
                # the most specific place found is right if it is the labelled commune or
                # the labelled neighbourhood (location) inside it
                ok = {g["commune"], g.get("location")}
                c["commune_old"] += o["location"] in ok
                c["commune_new"] += n["location"] in ok
            if o["location"] != n["location"] and len(diffs) < a.show:
                diffs.append(f'   old {o["location"]!s:14} new {n["location"]!s:14} ({n.get("wilaya")}) gold {g.get("commune") or g.get("location")} / {g.get("wilaya")}  <- {t[:80]!r}')
        line = f"== {name}: n={len(rows)}"
        if c["wilaya_n"]:
            line += f'  wilaya right: old {c["wilaya_old"]}/{c["wilaya_n"]}  new {c["wilaya_new"]}/{c["wilaya_n"]} (new found none: {c["wilaya_none_new"]})'
        if c["commune_n"]:
            line += f'  commune/neighbourhood right: old {c["commune_old"]}/{c["commune_n"]}  new {c["commune_new"]}/{c["commune_n"]}'
        print(line)
        print("\n".join(diffs))


if __name__ == "__main__":
    main()
