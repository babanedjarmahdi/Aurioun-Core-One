"""Thousands of utility variants built on the agency's real listings.

Only 282 of the agency's real texts mention water, a well, gas or electricity, and exactly one
mentions the Darija word "تريسيتي". A 1B model reads the majority, so the word is never learnt.

Each generated example keeps a REAL listing as its body (the agency's own KML placemarks and CRM
records) and changes only the utilities clause, drawing on the real words the agency uses
(تريسيتي، كهربا، الضو، الفوراج، بئر، الماء، الغاز). Everything else is still labelled by the
teacher, so the other fields keep their real distribution.

    python training/gen_utilities.py --n 2500 --out training/data/agency-synth/utilities.jsonl
"""

from __future__ import annotations

import argparse
import json
import os
import random
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import build_agency_lora as B  # noqa: E402

ROOT = B.ROOT
CRM_UTIL = os.path.join(ROOT, "training", "data", "agency-crm", "crm-utilities.jsonl")

# The electricity words the agency actually writes, in the order of how often they appear in its
# records: "كهربا" 106, "ضو" 47, "تريسيتي" 1 (the listing this work started from).
ELECTRIC = ["تريسيتي", "الكهرباء", "كهربا", "الضو", "ضو", "تريسيتي و الكهرباء"]
WATER = ["الماء", "ماء", "رابور الماء"]
WELL = ["الفوراج", "بئر", "الفوراج القديم"]
GAS = ["الغاز", "غاز المدينة"]
SEWER = ["الصرف الصحي"]
NET = ["الأنترنت"]

CLAUSE_LEADS = ["فيها", "فيه", "بها", "متوفر فيها", "موصولة بـ", "فيها كل من"]
JOINERS = [" و ", " + ", " ، "]


def clause(rng) -> tuple[str, list[str]]:
    """A utilities clause in the agency's phrasing, with the labels it implies."""
    kinds = rng.choices(["electric", "water", "well", "gas", "sewer", "net", "mixed"],
                        weights=[38, 18, 14, 10, 4, 4, 12])[0]
    if kinds == "mixed":
        picks = rng.sample([("electric", ELECTRIC), ("water", WATER), ("well", WELL),
                            ("gas", GAS), ("sewer", SEWER), ("net", NET)], k=rng.choice([2, 2, 3]))
    else:
        picks = [(kinds, {"electric": ELECTRIC, "water": WATER, "well": WELL,
                          "gas": GAS, "sewer": SEWER, "net": NET}[kinds])]
    words, labels = [], []
    for kind, pool in picks:
        words.append(rng.choice(pool))
        label = {"electric": "كهرباء", "water": "ماء", "well": "بئر", "gas": "غاز",
                 "sewer": "صرف صحي", "net": "إنترنت"}[kind]
        if label not in labels:
            labels.append(label)
    text = rng.choice(CLAUSE_LEADS) + " " + JOINERS[0].join(words)
    return text, labels


def insert(text: str, piece: str, rng) -> str:
    """Put the clause before the first price word when there is one, else at the end."""
    m = re.search(r"(طالب|السعر|عطاولو|قومولو|اخر كلام|للمتر)", text)
    if m and m.start() > 8:
        return (text[:m.start()] + piece + " " + text[m.start():]).strip()
    return (text + " " + piece).strip()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=2500)
    ap.add_argument("--out", default=os.path.join(ROOT, "training", "data", "agency-synth", "utilities.jsonl"))
    ap.add_argument("--seed", type=int, default=11)
    a = ap.parse_args()
    rng = random.Random(a.seed)

    base = [json.loads(l) for l in open(B.KML, encoding="utf-8")]
    if os.path.exists(B.CRM):
        base += [json.loads(l) for l in open(B.CRM, encoding="utf-8")]
    if os.path.exists(CRM_UTIL):
        base += [json.loads(l) for l in open(CRM_UTIL, encoding="utf-8")]
    # Keep the real texts that already carry a utility word: they are the closest to the target.
    seen, uniq = set(), []
    for r in base:
        k = B.norm_place(r["text"])
        if k in seen or len(k) < 25:
            continue
        seen.add(k)
        uniq.append(r)
    print(f"base listings: {len(uniq)}")

    texts, labels = [], []
    for i in range(a.n):
        r = uniq[rng.randrange(len(uniq))]
        piece, lab = clause(rng)
        texts.append(insert(r["text"], piece, rng))
        labels.append(lab)

    extractions = []
    for i in range(0, len(texts), 100):
        extractions += B.ask_rules(texts[i:i + 100])

    rows = []
    for i, (t, e, lab) in enumerate(zip(texts, extractions, labels), 1):
        target = B.target_from_rules(t, e)
        target["utilities"] = lab           # what the clause we inserted says; never the teacher's guess
        rows.append({"id": f"synth-util-{i:05d}", "text": t, "targets": target})

    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    with open(a.out, "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    trisiti = sum("تريسيتي" in r["text"] for r in rows)
    print(json.dumps({"out": a.out, "generated": len(rows), "with_trisiti": trisiti,
                      "with_electric_label": sum("كهرباء" in r["targets"]["utilities"] for r in rows)},
                     ensure_ascii=False))


if __name__ == "__main__":
    main()
