"""Merge the new listing corpus into the classifier's training splits.

    python training/prepare_listing_data.py --mlm-data <terraflow-mlm>/data \
        --new training/data/listings_new.jsonl --out training/data/listing-splits

Writes the four files terraflow-mlm's trainer expects:
  candidate_supplement_train.jsonl   previous train + new records (85% of new groups)
  candidate_supplement_val.jsonl     previous val   + new records (15% of new groups)
  test.jsonl                         unchanged (held out)
  locked_independent_benchmark_200.jsonl  unchanged (held out)

New records are split by `group`, so a listing and its reordered copies never straddle
train and validation. The trainer's own leakage filter still runs on top of this.
"""

import argparse
import hashlib
import json
import os
import shutil


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mlm-data", required=True)
    ap.add_argument("--new", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--val-share", type=float, default=0.15)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    for name in ("test.jsonl", "locked_independent_benchmark_200.jsonl"):
        shutil.copyfile(os.path.join(args.mlm_data, name), os.path.join(args.out, name))

    train = [json.loads(l) for l in open(os.path.join(args.mlm_data, "candidate_supplement_train.jsonl"), encoding="utf-8")]
    val = [json.loads(l) for l in open(os.path.join(args.mlm_data, "candidate_supplement_val.jsonl"), encoding="utf-8")]
    added = {"train": 0, "val": 0}
    for line in open(args.new, encoding="utf-8"):
        r = json.loads(line)
        rec = {
            "id": r["id"],
            "input_text": r["text"],
            "targets": {k: v for k, v in r["labels"].items()},
            # Keeps the trainer's "real listing" weighting honest: only non-synthetic text
            # taken from real sources counts as authentic.
            "provenance": "TIER_1_VERIFIED_AUTHENTIC" if not r["synthetic"] and r["source"] in ("kml_1000", "crm_xlsx") else "TIER_4_SYNTHETIC_AUGMENTED",
            "source": r["source"],
        }
        bucket = int(hashlib.sha256(r["group"].encode()).hexdigest(), 16) % 1000 / 1000
        if bucket < args.val_share:
            val.append(rec)
            added["val"] += 1
        else:
            train.append(rec)
            added["train"] += 1
    for name, recs in (("candidate_supplement_train.jsonl", train), ("candidate_supplement_val.jsonl", val)):
        with open(os.path.join(args.out, name), "w", encoding="utf-8") as f:
            for r in recs:
                f.write(json.dumps(r, ensure_ascii=False) + "\n")
    print(json.dumps({"train": len(train), "val": len(val), "added": added}))


if __name__ == "__main__":
    main()
