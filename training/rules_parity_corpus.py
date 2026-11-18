"""Collect every listing-like text available locally into one file for parity tests of the
native rule engine against the JavaScript one. The output holds private texts (CRM notes,
phones): it is written under training/data/, which is git-ignored.

    python training/rules_parity_corpus.py --mlm-data <terraflow-mlm/data> --out training/data/rules-parity-texts.jsonl
"""

import argparse
import glob
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))


def texts_from(path):
    for line in open(path, encoding="utf-8"):
        line = line.strip()
        if not line:
            continue
        try:
            r = json.loads(line)
        except json.JSONDecodeError:
            continue
        for k in ("text", "input_text", "description", "raw_text"):
            if isinstance(r.get(k), str):
                yield r[k]
                break


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mlm-data", required=True)
    ap.add_argument("--out", default=os.path.join(HERE, "data", "rules-parity-texts.jsonl"))
    a = ap.parse_args()
    sources = sorted(glob.glob(os.path.join(a.mlm_data, "*.jsonl"))) + [
        os.path.join(HERE, "data", "listings_new.jsonl"), os.path.join(HERE, "data", "intents.jsonl"),
        *sorted(glob.glob(os.path.join(HERE, "intent_test*.jsonl")))]
    seen, out = set(), []
    for s in sources:
        if os.path.exists(s):
            for t in texts_from(s):
                if t not in seen:
                    seen.add(t)
                    out.append(t)
    with open(a.out, "w", encoding="utf-8") as f:
        for t in out:
            f.write(json.dumps({"text": t}, ensure_ascii=False) + "\n")
    print(json.dumps({"texts": len(out), "sources": len(sources), "out": a.out}))


if __name__ == "__main__":
    main()
