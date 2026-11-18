"""Which keyword-routed requests does the intent model actually change, and is it right?

Runs every text through a running Core (management API) and records the understanding.
Run it twice, once with the text-encoder disabled (keyword/rule decision, with matched
keywords) and once enabled (final decision), then compare with --compare.

    python training/gate_analysis.py --base http://127.0.0.1:7399 --out A.jsonl
    python training/gate_analysis.py --compare A.jsonl B.jsonl

Gold labels: the intent test sets, plus every listing text from terraflow-mlm/data and
training/data/listings_new.jsonl (gold: listing.analyze).
"""

import argparse
import collections
import glob
import json
import os
import sys
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
TYPE_TO_LABEL = {"calculate": "calculate", "remember": "memory.remember", "recall": "memory.recall", "capabilities": "help",
                 "greeting": "greeting", "search": "property.search", "delegate": "listing.analyze", "unknown": "out_of_scope"}


def corpus(mlm_data):
    rows, seen = [], set()
    for f in ("intent_test2_frozen.jsonl", "intent_test_handwritten.jsonl", "intent_test3_questions.jsonl"):
        for l in open(os.path.join(HERE, f), encoding="utf-8"):
            if l.strip():
                r = json.loads(l)
                if r["text"] not in seen:
                    seen.add(r["text"])
                    rows.append({"text": r["text"], "gold": r["intent"], "set": f.split(".")[0]})
    files = sorted(glob.glob(os.path.join(mlm_data, "*.jsonl"))) + [os.path.join(HERE, "data", "listings_new.jsonl")]
    for f in files:
        for l in open(f, encoding="utf-8"):
            try:
                r = json.loads(l)
            except json.JSONDecodeError:
                continue
            t = r.get("text") or r.get("input_text")
            if isinstance(t, str) and t.strip() and t not in seen:
                seen.add(t)
                rows.append({"text": t, "gold": "listing.analyze", "set": "listings"})
    return rows


def ask(base, text):
    req = urllib.request.Request(base + "/v1/ask", data=json.dumps({"text": text}).encode(), headers={"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.loads(r.read())["understanding"]


def run(a):
    rows = corpus(a.mlm_data)
    with open(a.out, "w", encoding="utf-8") as f:
        for r in rows:
            u = ask(a.base, r["text"])
            it = u["intent"]
            hits = sorted({h for route in it.get("routes", []) for h in route.get("matched", [])})
            f.write(json.dumps({**r, "type": it["type"], "source": u.get("source"), "hits": hits, "model": u.get("model")}, ensure_ascii=False) + "\n")
    print(f"{len(rows)} texts -> {a.out}")


def compare(a):
    A = [json.loads(l) for l in open(a.files[0], encoding="utf-8")]
    B = [json.loads(l) for l in open(a.files[1], encoding="utf-8")]
    assert [x["text"] for x in A] == [x["text"] for x in B]
    stats = collections.Counter()
    by_hits = collections.defaultdict(collections.Counter)
    changes = []
    for x, y in zip(A, B):
        if x["type"] != "delegate":
            continue  # only keyword-routed requests matter here
        q = x["text"].strip().endswith(("?", "؟"))
        k = min(len(x["hits"]), 4)
        good_kw = TYPE_TO_LABEL[x["type"]] == x["gold"]
        good_model = TYPE_TO_LABEL[y["type"]] == x["gold"]
        key = ("question" if q else "statement", k)
        by_hits[key]["n"] += 1
        by_hits[key]["model_changed"] += x["type"] != y["type"]
        by_hits[key]["model_fixed"] += (not good_kw) and good_model
        by_hits[key]["model_broke"] += good_kw and not good_model
        stats["delegate"] += 1
        if x["type"] != y["type"]:
            changes.append((key, x["gold"], y["type"], (y.get("model") or {}).get("confidence"), x["hits"], x["text"][:90]))
    print("keyword-routed requests:", stats["delegate"])
    print(f'{"form":10} {"hits":>4} {"n":>6} {"changed":>8} {"fixed":>6} {"broke":>6}')
    for key in sorted(by_hits):
        c = by_hits[key]
        print(f'{key[0]:10} {key[1]:>4} {c["n"]:>6} {c["model_changed"]:>8} {c["model_fixed"]:>6} {c["model_broke"]:>6}')
    print("\nchanges made by the model (form/hits, gold, model decision, confidence, keywords, text):")
    for ch in changes:
        print("  ", ch)


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:7399")
    ap.add_argument("--mlm-data", default="E:/New folder (3)/TRF Project/terraflow-mlm/data")
    ap.add_argument("--out")
    ap.add_argument("--compare", dest="files", nargs=2)
    a = ap.parse_args()
    compare(a) if a.files else run(a)


if __name__ == "__main__":
    main()
