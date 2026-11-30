"""Build chat-format training data for the real-estate LoRA from the agency's own listings.

The agency's Google Earth placemarks (487 real listings, training/data/agency-kml/placemarks.jsonl)
and the hand-labelled RE-Gold sets are turned into `messages` JSONL that `training/train_lora.py`
reads, so the real-estate Expert learns to read a listing itself instead of leaning on rules.

Teacher labels:
  - RE-Gold v0 + holdout (300 records): hand labels, used as gold.
  - The agency placemarks: `listing-rules` (the built Expert) is read as the teacher, because it
    already encodes the agency's conventions (per-metre shorthand, price words, deeds). This is
    the scaffold the Expert absorbs; it is not a rule the production path keeps.

    python training/build_agency_lora.py --out training/data/agency-lora

Output:
  <out>/train.jsonl, <out>/val.jsonl, <out>/schema.json, <out>/report.json
"""

from __future__ import annotations

import argparse
import collections
import glob
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
KML = os.path.join(ROOT, "training", "data", "agency-kml", "placemarks.jsonl")
CRM = os.path.join(ROOT, "training", "data", "agency-crm", "crm-properties.jsonl")
SYNTH = os.path.join(ROOT, "training", "data", "agency-synth", "multideed.jsonl")
GOLD = os.path.join(ROOT, "training", "data", "re-gold")
RULES = os.path.join(ROOT, "target", "release", "listing-rules.exe")
RULES_DIR = os.path.join(ROOT, "experts", "listing-rules", "2.6.0")

SCHEMA = {
    "property_type": "أرض|جنان|مستثمرة|استصلاح فلاحي|مزرعة|بلاطفورم|كركاس|سومي فيني|سومي فيني افونسي|"
                     "منزل|فيلا|شقة|ستوديو|محل تجاري|كراج|مستودع|عمارة|كذا+كذا|null",
    "status": "متوفر|للإيجار|مبادلة",
    "deed_type": "acte_notarie|livret_foncier|certificat_possession|decision_attribution|"
                 "acte_sous_seing_prive|papier_timbre|non_specifie|mixed",
    "area_m2": "المساحة الكلية م² (مجموع الأجزاء)",
    "area_parts": "[{\"deed_type\":..,\"area_m2\":..}] عند تعدد العقود، وإلا []",
    "price_asking": "{\"total_million\":N|null,\"per_meter\":N|null} المطلوب؛ للمتر=دج/م² (14 للمتر=14000)",
    "price_bargain": "{\"total_million\":N|null,\"per_meter\":N|null} عطاولو/عطاو/وصلت لـ",
    "price_estimated": "{\"total_million\":N|null,\"per_meter\":N|null} قومولو/التقويم",
    "deal": "null أو {\"intent\":\"exchange\"|\"sell_or_exchange\"|\"sell_to_buy\",\"wants_type\":..,\"wants_area_m2\":..,\"top_up_million\":..}",
    "utilities": "[ماء,بئر,كهرباء,غاز,صرف صحي,إنترنت]",
    "location": "المكان كما كُتب أو null",
    "phone": "الهاتف كما كُتب أو null",
}

SYSTEM = (
    "أنت خبير عقاري جزائري. تقرأ نص إعلان عقاري كما كتبه صاحب المكتب وتخرج JSON فقط، "
    "من غير شرح ولا تعليق. لا تخمّن: ما لا يقوله النص يكون null. "
    "المساحة الكلية هي مجموع أجزاء الأرض عند تعدد العقود. سعر «للمتر» بالدينار للمتر المربع."
)


def norm_place(s: str) -> str:
    return s.replace("أ", "ا").replace("إ", "ا").replace("آ", "ا").replace("ى", "ي").replace("ة", "ه").strip()


def utilities_of(text: str) -> list[str]:
    """What the listing says is available. Label-building only (the Expert learns it, it is not a rule)."""
    t = norm_place(text)
    table = [
        ("ماء", ["ماء", "رابور"]),
        ("بئر", ["بئر", "بير", "فوراج", "forage"]),
        ("كهرباء", ["كهرباء", "تريسيتي", "electricite"]),
        ("غاز", ["غاز"]),
        ("صرف صحي", ["صرف صحي", "assainissement"]),
        ("إنترنت", ["انترنت", "fibre"]),
    ]
    return [label for label, pats in table if any(p in t for p in pats)]


def phones_of(text: str) -> str | None:
    import re
    m = re.search(r"0[5-7](?:[.\s]?\d){8}", text)
    return m.group(0) if m else None


def ask_rules(texts: list[str]) -> list[dict]:
    env = dict(os.environ, AURIOUN_MODEL_DIR=os.path.join(RULES_DIR, "model"))
    req = json.dumps({"id": 1, "op": "invoke", "capability": "listing.extract", "input": {"texts": texts}},
                     ensure_ascii=False)
    r = subprocess.run([RULES], input=(req + "\n").encode("utf-8"), capture_output=True, env=env,
                       cwd=RULES_DIR, check=True)
    return json.loads(r.stdout.decode("utf-8").splitlines()[0])["result"]["extractions"]


def price_block(total, per_meter):
    return {"total_million": total, "per_meter": per_meter}


DEED_WORDS = [
    ("acte_sous_seing_prive", ["عرفي", "عرفيه"]),
    ("acte_notarie", ["موثق", "بوتكي", "مسجل", "محفظ", "شهر"]),
    ("livret_foncier", ["دفتر عقاري", "الدفتر العقاري"]),
    ("certificat_possession", ["شهاده حيازه", "شهادة حيازة"]),
    ("decision_attribution", ["قرار تخصيص", "قرار استفاد", "استفاد"]),
    ("papier_timbre", ["تيمبر", "طابع"]),
]


def area_parts_of(text: str) -> tuple[list[dict], float | None]:
    """Parts of a plot covered by different deeds ("40م عرفي 39 مسجل"): each area with its deed.

    The unit is often written once ("40م عرفي 39 مسجل"), so a bare number just before a deed
    word is that deed's area.
    """
    import re
    t = norm_place(text)
    parts = []
    for code, words in DEED_WORDS:
        for w in words:
            for m in re.finditer(re.escape(w), t):
                before = t[max(0, m.start() - 22): m.start()]
                # The number may be separated from its deed word by a short qualifier
                # ("60 شوية عرفي", "100 و شوية عرفي"), but never by another number.
                hit = re.search(r"(\d+(?:[.,]\d+)?)\s*(?:م²|م2|متر مربع|متر|م)?[^\d]{0,14}$", before)
                if not hit:
                    continue
                area = float(hit.group(1).replace(",", "."))
                if not (10 <= area < 100000):
                    continue
                parts.append({"deed_type": code, "area_m2": area,
                              "at": m.start() - len(hit.group(0))})
    distinct = {p["deed_type"] for p in parts}
    if len(distinct) < 2:
        return [], None
    seen, uniq = set(), []
    for p in sorted(parts, key=lambda p: p["at"]):
        key = (p["deed_type"], p["area_m2"])
        if key in seen:
            continue
        seen.add(key)
        uniq.append({"deed_type": p["deed_type"], "area_m2": p["area_m2"]})
    return uniq, round(sum(p["area_m2"] for p in uniq), 2)


def _money_after(t: str, words: list[str]) -> dict | None:
    """The first amount stated after one of `words` ("عطاولو 12", "قومولو 2000 مليون")."""
    import re
    for w in words:
        for m in re.finditer(re.escape(w) + r"\s*:?\s*(\d+(?:[.,]\d+)?)", t):
            amount = float(m.group(1).replace(",", "."))
            tail = t[m.end(): m.end() + 14]
            if "للمتر" in tail or "للمترا" in tail:
                per_meter = amount * 10000 if amount < 10 else (amount * 1000 if amount < 100 else amount)
                return {"total_million": None, "per_meter": per_meter}
            if "مليار" in tail:
                return {"total_million": amount * 1000, "per_meter": None}
            if "مليون" in tail or "ملاين" in tail:
                return {"total_million": amount, "per_meter": None}
            if amount >= 100:
                return {"total_million": None, "per_meter": amount}
            return {"total_million": None, "per_meter": amount * 1000}
    return None


def bargain_of(text: str) -> dict | None:
    """The buyer's offer / the price the owner let go to ("عطاولو 12", "عطاو 15000")."""
    return _money_after(norm_place(text), ["عطاولو", "عطاو", "عطاوله", "وصلت ل", "وصلتلي", "قالولو", "عرضو"])


def estimated_of(text: str) -> dict | None:
    """A valuation the owner states ("قومولو", "التقويم", "مقدّر")."""
    return _money_after(norm_place(text), ["قومولو", "قومو", "التقويم", "مقدر", "تقدير"])


def target_from_rules(t: str, e: dict) -> dict:
    """The Expert's answer for one listing, from the teacher's reading plus what the text states."""
    d = e.get("deal") or None
    deal = None
    if d:
        deal = {
            "intent": d.get("intent") or "exchange",
            "wants_type": d.get("wants_type"),
            "wants_area_m2": d.get("wants_area_m2"),
            "top_up_million": d.get("top_up_million"),
        }
    per_meter = e.get("price_per_meter")
    total = e.get("price_in_million")
    parts, total_area = area_parts_of(t)
    return {
        "property_type": e.get("property_type"),
        "status": e.get("status") or "متوفر",
        "deed_type": "mixed" if parts else (e.get("deed_type") or "non_specifie"),
        "area_m2": total_area if parts else e.get("area_m2"),
        "area_parts": parts,
        "price_asking": price_block(total, per_meter),
        "price_bargain": bargain_of(t),
        "price_estimated": estimated_of(t),
        "deal": deal,
        "utilities": utilities_of(t),
        "location": e.get("location"),
        "phone": e.get("phone") or phones_of(t),
    }


def load_gold(prefix: str) -> list[dict]:
    rows = {r["id"]: r for r in (json.loads(l) for l in open(os.path.join(GOLD, f"{prefix}candidates.jsonl"), encoding="utf-8"))}
    for p in sorted(glob.glob(os.path.join(GOLD, f"{prefix}labels_*.txt"))):
        for line in open(p, encoding="utf-8"):
            if not line.strip() or line.startswith("#"):
                continue
            i, typ, tx, deed, area, src, price, ppm, amb = (line.rstrip("\n").split("|") + [""] * 9)[:9]
            if i not in rows:
                continue
            num = lambda v: float(v) if v else None
            rows[i]["gold"] = {
                "property_type": None if typ in ("?", "-") else typ,
                "status": {"0": "متوفر", "1": "مبادلة", "r": "للإيجار"}.get(tx, "متوفر"),
                "deed_type": deed or "non_specifie",
                "area_m2": num(area),
                "price_in_million": num(price),
                "price_per_meter": num(ppm),
                "ambiguous": set(a for a in amb.split(",") if a),
            }
    return [r for r in rows.values() if "gold" in r]


def gold_target(rec: dict) -> dict:
    g = rec["gold"]
    return {
        "property_type": g["property_type"],
        "status": g["status"],
        "deed_type": g["deed_type"],
        "area_m2": g["area_m2"],
        "area_parts": [],
        "price_asking": price_block(g["price_in_million"], g["price_per_meter"]),
        "price_bargain": None,
        "price_estimated": None,
        "deal": None,
        "utilities": utilities_of(rec["text"]),
        "location": None,
        "phone": phones_of(rec["text"]),
    }


def example(text: str, target: dict) -> dict:
    # Flat mirrors of the asking price, so the trainer's per-field scoring and older consumers
    # (the CRM's price/price_per_meter) find them at the top level too.
    target["price_in_million"] = target["price_asking"]["total_million"]
    target["price_per_meter"] = target["price_asking"]["per_meter"]
    return {"task": "listing", "messages": [
        {"role": "system", "content": SYSTEM},
        {"role": "user", "content": "المخطط: " + json.dumps(SCHEMA, ensure_ascii=False, separators=(",", ":")) +
                                   "\n\nالإعلان:\n" + text},
        {"role": "assistant", "content": json.dumps(target, ensure_ascii=False)},
    ]}


def crm_selection(rows: list[dict], cap: int) -> list[dict]:
    """CRM rows that teach the fields the KML set barely covers, then a fill.

    Area split over several deeds, rent, utilities, bargain ("عطاولو") and per-metre prices are
    rare in the agency's map exports but common in its CRM; picking by feature first gives each of
    them examples at the same training cost.
    """
    t = lambda r: norm_place(r["text"])
    buckets = [
        (30, lambda s: "عرفي" in s and ("مسجل" in s or "موثق" in s or "دفتر" in s)),
        (220, lambda s: "للكراء" in s or "للايجار" in s or "الايجار" in s),
        (220, lambda s: any(w in s for w in ["فوراج", "تريسيتي", "بئر", "كهرباء", "غاز", "ماء"])),
        (150, lambda s: any(w in s for w in ["عطاولو", "عطاو", "قومولو", "قومو", "التقويم"])),
        (250, lambda s: "للمتر" in s or "للمترا" in s),
    ]
    seen, picked = set(), []
    for limit, pred in buckets:
        n = 0
        for r in rows:
            if n >= limit:
                break
            if r["id"] in seen:
                continue
            if pred(t(r)):
                seen.add(r["id"])
                picked.append(r)
                n += 1
    for r in rows:
        if len(picked) >= cap:
            break
        if r["id"] not in seen:
            seen.add(r["id"])
            picked.append(r)
    return picked[:cap]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=os.path.join(ROOT, "training", "data", "agency-lora"))
    ap.add_argument("--val", type=float, default=0.12)
    ap.add_argument("--crm-max", type=int, default=1000,
                    help="CRM listings to add (feature-first selection); 0 = none")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)

    places = [json.loads(l) for l in open(KML, encoding="utf-8")]
    if a.crm_max and os.path.exists(CRM):
        crm_rows = [json.loads(l) for l in open(CRM, encoding="utf-8")]
        known = {norm_place(p["text"]) for p in places}
        crm_rows = [r for r in crm_rows if norm_place(r["text"]) not in known]
        places += crm_selection(crm_rows, a.crm_max)

    texts = [p["text"] for p in places]
    extractions = []
    for i in range(0, len(texts), 100):
        extractions += ask_rules(texts[i:i + 100])

    kml_examples = [example(p["text"], target_from_rules(p["text"], e)) for p, e in zip(places, extractions)]

    gold = load_gold("") + load_gold("holdout_")
    gold_examples = [example(g["text"], gold_target(g)) for g in gold]

    # Generated multi-deed / rent examples carry their own targets (training/gen_multideed.py):
    # every sixth one goes to validation, so the metric actually contains the case instead of an
    # empty set that scores 1.0 for free.
    synth_train, synth_val = [], []
    if os.path.exists(SYNTH):
        for i, r in enumerate(json.loads(l) for l in open(SYNTH, encoding="utf-8")):
            ex = example(r["text"], {k: v for k, v in r["targets"].items()})
            (synth_val if i % 6 == 0 else synth_train).append(ex)
    # Utility variants built on the real listings (training/gen_utilities.py): every eighth one is
    # held out, so utilities accuracy is measured on the words it must learn.
    UTIL = os.path.join(ROOT, "training", "data", "agency-synth", "utilities.jsonl")
    if os.path.exists(UTIL):
        for i, r in enumerate(json.loads(l) for l in open(UTIL, encoding="utf-8")):
            ex = example(r["text"], {k: v for k, v in r["targets"].items()})
            (synth_val if i % 8 == 0 else synth_train).append(ex)

    all_ex = kml_examples + gold_examples
    # deterministic split by hash of the text
    import hashlib
    def is_val(ex):
        return int(hashlib.sha256(ex["messages"][1]["content"].encode()).hexdigest(), 16) % 1000 < a.val * 1000
    val = [e for e in all_ex if is_val(e)] + synth_val
    train = [e for e in all_ex if not is_val(e)] + synth_train

    for name, rows in (("train", train), ("val", val)):
        with open(os.path.join(a.out, f"{name}.jsonl"), "w", encoding="utf-8") as f:
            for e in rows:
                f.write(json.dumps(e, ensure_ascii=False) + "\n")
    json.dump(SCHEMA, open(os.path.join(a.out, "schema.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)

    stats = collections.Counter()
    for e in all_ex:
        t = json.loads(e["messages"][-1]["content"])
        stats["status:" + (t["status"] or "-")] += 1
        stats["has_deal"] += bool(t["deal"])
        stats["has_bargain"] += bool(t["price_bargain"])
        stats["has_utilities"] += bool(t["utilities"])
    report = {"total": len(all_ex), "kml": len(kml_examples), "gold": len(gold_examples),
              "train": len(train), "val": len(val), "stats": dict(stats)}
    json.dump(report, open(os.path.join(a.out, "report.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print(json.dumps(report, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
