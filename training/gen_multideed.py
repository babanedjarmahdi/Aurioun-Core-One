"""Generate multi-deed and rent examples for the agency LoRA.

The agency's real records contain the multi-deed pattern only a handful of times ("عقد مسجل +
عرفي", "70م 70م عقد مسجل + شوية عرفي", "فوسيكار مسجل و به قليل عرفي"), which is why the Expert
could not learn it. This script writes examples in the agency's own phrasing: one plot covered by
two deeds, each with its own area, plus the price words (طالب / عطاولو / قومولو), utilities and an
optional exchange clause — all drawn from the lexicon the agency uses.

Labels are computed by the same functions that label the rest of the corpus
(`build_agency_lora.area_parts_of`, `bargain_of`, `estimated_of`, `utilities_of`), so a generated
text and its target cannot disagree.

    python training/gen_multideed.py --out training/data/agency-synth/multideed.jsonl --n 140
"""

from __future__ import annotations

import argparse
import json
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import build_agency_lora as B  # noqa: E402

ROOT = B.ROOT

PLACES = [
    ("غرداية", "بني يزقن"), ("ورقلة", "القرارة"), ("بسكرة", "طولقة"), ("الجلفة", "عين وسارة"),
    ("البليدة", "بوفاريك"), ("سطيف", "الهضاب"), ("وهران", "سيدي الهواري"), ("قسنطينة", "بوالصوف"),
    ("تلمسان", "المنصورة"), ("بجاية", "أقبو"), ("برج بوعريريج", "رأس الوادي"), ("تيارت", "فرندة"),
    ("المسيلة", "بوسعادة"), ("الأغواط", "أفلو"), ("تيزي وزو", "ذراع بن خدة"), ("عنابة", "سيدي سالم"),
]

DEED_PAIRS = [
    ("عرفي", "acte_sous_seing_prive", "مسجل", "acte_notarie"),
    ("موثق", "acte_notarie", "عرفي", "acte_sous_seing_prive"),
    ("دفتر عقاري", "livret_foncier", "عرفي", "acte_sous_seing_prive"),
    ("شهادة حيازة", "certificat_possession", "عرفي", "acte_sous_seing_prive"),
    ("قرار تخصيص", "decision_attribution", "عرفي", "acte_sous_seing_prive"),
    ("مسجل", "acte_notarie", "شوية عرفي", "acte_sous_seing_prive"),
]

UTILS = [
    # "تريسيتي" is the Darija word the agency writes for electricity and the weakest utilities
    # token; it appears in most examples on purpose.
    "فيها الفوراج و تريسيتي", "فيها تريسيتي و الماء", "فيها تريسيتي", "فيها تريسيتي و الغاز",
    "فيها الماء و الكهرباء", "فيها بئر", "فيها الغاز و الماء", "فيها الكهرباء فقط",
    "فيها الفوراج", "",
]
EXTRAS = ["", "قريبة من الطريق الوطني", "داخل المدينة", "على الشارع", "فيها دار قديمة"]

RENT = [
    "شقة F{rooms} للكراء {place} {area}م² {price} ملاين في الشهر عقد موثق",
    "منزل للكراء {place} {area} متر {price} ملاين شهريا بدل الضمان {dep} ملاين",
    "محل تجاري للكراء {place} {area}م² {price} ملاين في الشهر دفتر عقاري",
    "شقة للكراء {place} {area}م² {price} ملاين شهريا بدون وثائق",
]


def money_word(rng, kind: str) -> tuple[str, dict]:
    """A price clause and the target block it produces."""
    if kind == "per_meter":
        n = rng.choice([4, 8, 10, 12, 14, 18, 20, 25, 30, 33, 45, 60])
        return f"طالب {n} للمتر", {"total_million": None, "per_meter": n * (10000 if n < 10 else 1000)}
    n = rng.choice([120, 180, 250, 320, 450, 600, 750, 800, 950, 1200, 1500, 2200, 3000, 4500])
    return f"طالب {n} مليون", {"total_million": n, "per_meter": None}


def bargain(rng):
    n = rng.choice([10, 12, 15, 18, 22, 28, 35, 40, 55, 70, 90])
    if rng.random() < 0.5:
        return f"عطاولو {n} للمتر", {"total_million": None, "per_meter": n * (10000 if n < 10 else 1000)}
    return f"عطاولو {n} مليون", {"total_million": n, "per_meter": None}


def estimated(rng):
    n = rng.choice([150, 200, 260, 340, 480, 700, 900, 1400])
    return f"قومولو {n} مليون", {"total_million": n, "per_meter": None}


def multideed(rng, i: int) -> dict:
    wilaya, commune = rng.choice(PLACES)
    a1 = rng.choice([30, 35, 40, 45, 50, 60, 70, 80, 90, 100, 120, 150, 180, 200, 250, 300])
    a2 = rng.choice([20, 25, 30, 39, 45, 50, 60, 70, 80, 90, 100, 120, 150])
    w1, d1, w2, d2 = rng.choice(DEED_PAIRS)
    ptype = rng.choice(["أرض", "أرض", "أرض", "منزل", "فيلا"])
    head = rng.choice([f"{ptype} {a1}م {w1} {a2} {w2}", f"{ptype} {a1}م {w2} {a2}م {w1}",
                       f"{ptype} {a1} متر {w1} و {a2} {w2}"])
    price_text, asking = money_word(rng, rng.choice(["per_meter", "total"]))
    parts = [head, rng.choice(EXTRAS), rng.choice(UTILS), price_text]
    target_extra = {"price_bargain": None, "price_estimated": None}
    if rng.random() < 0.5:
        t, b = bargain(rng)
        parts.append(t)
        target_extra["price_bargain"] = b
    if rng.random() < 0.25:
        t, e = estimated(rng)
        parts.append(t)
        target_extra["price_estimated"] = e
    deal = None
    status = "متوفر"
    if rng.random() < 0.45:
        top = rng.choice([50, 80, 100, 150, 200, 250])
        wants = rng.choice(["بارض", "بمنزل", "بشقة", "بسيارة"])
        parts.append(rng.choice([f"يقبل المبادلة {wants} وزيادة مال {top} مليون",
                                 f"مبادلة {wants} مع زيادة {top} مليون",
                                 f"للبيع أو المبادلة {wants} و زيادة {top}مليون"]))
        deal = {"intent": "sell_or_exchange", "wants_type": wants[1:] if wants else None,
                "wants_area_m2": None, "top_up_million": top}
        status = "مبادلة" if rng.random() < 0.5 else "متوفر"
    place = rng.choice([f"في {wilaya}", f"بـ{commune}", f"ناحية {commune}", ""])
    parts.insert(1, place)
    text = " ".join(p for p in parts if p).strip()
    if rng.random() < 0.4:
        text += f" 0{rng.choice([5,6,7])}{rng.randint(10000000, 99999999)}"

    label_parts, total = B.area_parts_of(text)
    target = {
        "property_type": ptype,
        "status": status,
        "deed_type": "mixed",
        "area_m2": total if total is not None else a1 + a2,
        "area_parts": label_parts,
        "price_asking": asking,
        "price_bargain": target_extra["price_bargain"] or B.bargain_of(text),
        "price_estimated": target_extra["price_estimated"] or B.estimated_of(text),
        "deal": deal,
        "utilities": B.utilities_of(text),
        "location": None,
        "phone": B.phones_of(text),
    }
    return {"id": f"synth-md-{i:04d}", "text": text, "targets": target, "kind": "multideed"}


def rent(rng, i: int) -> dict:
    wilaya, commune = rng.choice(PLACES)
    area = rng.choice([45, 55, 60, 70, 75, 80, 90, 100, 110, 120, 140, 180])
    price = rng.choice([3, 3.5, 4, 5, 6, 7, 8, 9, 10, 12, 15])
    template = rng.choice(RENT)
    text = template.format(rooms=rng.choice([2, 3, 4]), place=rng.choice([f"في {wilaya}", f"بـ{commune}"]),
                           area=area, price=price, dep=rng.choice([1, 2, 3]))
    if rng.random() < 0.5:
        text += " " + rng.choice(UTILS)
    ptype = "شقة" if "شقة" in text else ("محل تجاري" if "محل" in text else "منزل")
    deed = "acte_notarie" if "موثق" in text else ("livret_foncier" if "دفتر" in text else "non_specifie")
    target = {
        "property_type": ptype, "status": "للإيجار", "deed_type": deed,
        "area_m2": area, "area_parts": [],
        "price_asking": {"total_million": float(price), "per_meter": None},
        "price_bargain": None, "price_estimated": None, "deal": None,
        "utilities": B.utilities_of(text), "location": None, "phone": None,
    }
    return {"id": f"synth-rent-{i:04d}", "text": text, "targets": target, "kind": "rent"}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=os.path.join(ROOT, "training", "data", "agency-synth", "multideed.jsonl"))
    ap.add_argument("--n", type=int, default=140)
    ap.add_argument("--rent", type=int, default=20)
    ap.add_argument("--seed", type=int, default=7)
    a = ap.parse_args()
    rng = random.Random(a.seed)
    rows = [multideed(rng, i) for i in range(1, a.n + 1)]
    rows += [rent(rng, i) for i in range(1, a.rent + 1)]
    # A generated text whose labeler disagrees with its own construction is a bug, not a datum.
    bad = [r["id"] for r in rows if r["kind"] == "multideed" and (len(r["targets"]["area_parts"]) < 2
                                                                  or r["targets"]["area_m2"] is None)]
    if bad:
        print(f"{len(bad)} generated examples failed self-consistency: {bad[:5]}", file=sys.stderr)
    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    with open(a.out, "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    print(json.dumps({"out": a.out, "multideed": a.n, "rent": a.rent, "self_consistency_failures": len(bad)},
                     ensure_ascii=False))


if __name__ == "__main__":
    main()
