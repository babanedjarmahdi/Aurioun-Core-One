"""Build the LoRA fine-tuning set for the local language model (llm-local adapter
"terraflow-agency").

    python training/build_lora_data.py OUT_DIR

Two tasks, with the exact prompts the Core sends at run time:

1. listing -> JSON (property_type, status, deed_type, location, area_m2,
   price_in_million, price_per_meter, phone), from
   - ../Training Data/terraflow_kml_based_1000_cases.jsonl  (labels written for the KML pins)
   - ../Training Data/Training data.txt                     (200 + 44 labelled cases)
   - ../Training Data/CRM_GPT_Immobilier_Employees_V8_10_2_2.xlsx, sheet العقارات:
     type, status, location, area, phone from the agency's own columns; price read from
     the notes by the tools Expert (price.parse, agency convention); deed by listing-rules.
   Locations inferred from coordinates ("مستنتجة …") are set to null: they are not in
   the text, and learning them would teach the model to invent places.
2. order message -> quantity, generated from templates (Darija, MSA, French, English,
   digits / number words / duals, with model numbers that are not counts). No sentence of
   eval/sets/*.jsonl is used.

Split: KML by placemark (all variants of a pin on the same side), the rest at random;
10 % validation. Writes train.jsonl, val.jsonl, stats.json in OUT_DIR. Needs the Core
built (target/release/aurioun.exe) for the CRM prices and deeds.
"""

import json
import os
import random
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TD = os.path.join(os.path.dirname(ROOT), "Training Data")
sys.path.insert(0, os.path.join(ROOT, "training"))
sys.path.insert(0, os.path.join(ROOT, "eval"))
from build_corpus import read_xlsx  # noqa: E402  (standard-library xlsx reader)
from run import Core  # noqa: E402

FIELDS = ["property_type", "status", "deed_type", "location", "area_m2", "price_in_million", "price_per_meter", "phone"]
LISTING_PROMPT = ("Extract the real-estate listing fields as JSON with exactly these keys: " + ", ".join(FIELDS) +
                  ". price_in_million is the total in million centimes (1 مليار = 1000), price_per_meter is the price per m² as written. "
                  "Use null for anything the text does not say.\n\nListing:\n{text}")
QTY_PROMPT = "Customer message: \"{text}\"\nHow many units does the customer order? Reply with one number only."
rng = random.Random(20261119)


def num(v):
    if v is None or v == "":
        return None
    try:
        f = float(str(v).replace(",", "."))
    except ValueError:
        return None
    return int(f) if f == int(f) else round(f, 2)


def target(e):
    out = {f: e.get(f) for f in FIELDS}
    loc = out.get("location")
    if isinstance(loc, str) and ("مستنتج" in loc or "KML" in loc):
        out["location"] = None
    for f in ("area_m2", "price_in_million", "price_per_meter"):
        out[f] = num(out[f])
    if out.get("deed_type") == "non_specifie":
        out["deed_type"] = None
    return out


def listing_example(text, tgt, source, group):
    return {"group": group, "source": source, "task": "listing",
            "messages": [{"role": "user", "content": LISTING_PROMPT.format(text=text.strip())},
                         {"role": "assistant", "content": json.dumps(tgt, ensure_ascii=False)}]}


def kml():
    out = []
    for line in open(os.path.join(TD, "terraflow_kml_based_1000_cases.jsonl"), encoding="utf-8"):
        r = json.loads(line)
        t = target(r["expected"])
        # The KML status comes from the map folder the pin is in, not from the text.
        if t["status"] and not re.search(r"مباع|بيع|تباع|متوفر|للكراء|كراء|محجوز|vendu|disponible|à vendre|à louer", r["input"]):
            t["status"] = None
        out.append(listing_example(r["input"], t, "kml_1000", f"kml-{r['source_placemark_index']}"))
    return out


def training_txt():
    out = []
    for i, line in enumerate(open(os.path.join(TD, "Training data.txt"), encoding="utf-8")):
        if not line.strip().startswith("{"):
            continue
        r = json.loads(line)
        text, exp = (r["input"], r["expected"]) if "input" in r else (r["text"], r["target"])
        out.append(listing_example(text, target(exp), "training_txt", f"txt-{i}"))
    return out


TYPE_MAP = {"غير محدد": None, "محل": "محل تجاري"}


def crm():
    sheets = read_xlsx(os.path.join(TD, "CRM_GPT_Immobilier_Employees_V8_10_2_2.xlsx"))
    rows = sheets["العقارات"]
    head = [str(h) for h in rows[0]]
    col = {h: i for i, h in enumerate(head)}
    recs = []
    for r in rows[1:]:
        g = lambda h: r[col[h]] if col.get(h) is not None and col[h] < len(r) else None
        notes = str(g("ملاحظات") or "").strip()
        if len(notes) < 15:
            continue
        typ = g("نوع العقار")
        recs.append({"text": notes.replace(" | ", "\n"), "id": str(g("معرف العقار")),
                     "base": {"property_type": TYPE_MAP.get(typ, typ), "status": g("حالة العقار") or None,
                              "location": (str(g("الموقع/العنوان")).strip() or None) if g("الموقع/العنوان") not in (None, "مع المالك") else None,
                              "area_m2": num(g("المساحة (م²)")), "phone": (str(g("رقم المالك")).strip() or None) if g("رقم المالك") else None}})
    core = Core(os.path.join(ROOT, "target", "release", "aurioun.exe"), {})
    try:
        texts = [x["text"] for x in recs]
        prices, deeds = [], []
        for i in range(0, len(texts), 200):
            b = texts[i:i + 200]
            prices += core.post("/v1/invoke", {"capability": "listing.price", "input": {"texts": b}})["output"]["prices"]
            deeds += core.post("/v1/invoke", {"capability": "listing.extract", "input": {"texts": b}})["output"]["extractions"]
    finally:
        core.close()
    out = []
    for x, p, d in zip(recs, prices, deeds):
        t = dict(x["base"])
        t["deed_type"] = None if d.get("deed_type") in (None, "non_specifie") else d["deed_type"]
        t["price_in_million"] = num(p.get("price_in_million"))
        t["price_per_meter"] = num(p.get("price_per_meter"))
        out.append(listing_example(x["text"], {f: t.get(f) for f in FIELDS}, "crm_xlsx", f"crm-{x['id']}"))
    return out


# ---- orders ---------------------------------------------------------------------------------

NUM_WORDS = {
    "ar-dz": {1: ["وحدة", "واحد", "حبة وحدة"], 2: ["زوج"], 3: ["ثلاثة", "تلاتة"], 4: ["ربعة"], 5: ["خمسة"], 6: ["ستة"], 7: ["سبعة"], 8: ["ثمنية"],
              9: ["تسعة"], 10: ["عشرة"], 11: ["حداش"], 12: ["طناش"], 13: ["تلطاش"], 14: ["ربعطاش"], 15: ["خمسطاش"], 20: ["عشرين"], 30: ["ثلاثين"]},
    "ar": {1: ["واحد", "واحدة"], 2: ["اثنين"], 3: ["ثلاثة"], 4: ["أربعة"], 5: ["خمسة"], 6: ["ستة"], 7: ["سبعة"], 8: ["ثمانية"], 9: ["تسعة"], 10: ["عشرة"],
           20: ["عشرين"], 30: ["ثلاثين"]},
    "fr": {1: ["un", "une"], 2: ["deux"], 3: ["trois"], 4: ["quatre"], 5: ["cinq"], 6: ["six"], 8: ["huit"], 10: ["dix"], 12: ["douze"], 20: ["vingt"]},
    "en": {1: ["one", "a single"], 2: ["two", "a pair of"], 3: ["three"], 4: ["four"], 5: ["five"], 6: ["six"], 10: ["ten"], 12: ["twelve"], 20: ["twenty"]},
}
PRODUCTS = {
    "ar-dz": [("تلفون", "تلفونات", "تلفونين"), ("كرطونة", "كراطن", None), ("قارورة", "قارورات", "قارورتين"), ("بورطابل", "بورطابلات", None), ("حبة", "حبات", "حبتين")],
    "ar": [("هاتف", "هواتف", "هاتفين"), ("جهاز", "أجهزة", "جهازين"), ("علبة", "علب", "علبتين"), ("قطعة", "قطع", "قطعتين")],
    "fr": [("carton", "cartons", None), ("téléphone", "téléphones", None), ("boîte", "boîtes", None), ("pièce", "pièces", None)],
    "en": [("box", "boxes", None), ("phone", "phones", None), ("unit", "units", None), ("bottle", "bottles", None)],
}
MODELS = ["iPhone 16", "iPhone 14 Pro", "Galaxy A35", "Redmi Note 12", "Redmi 14C", "PS5", "Xbox Series S", "Oppo A79"]
FRAMES = {
    "ar-dz": ["بغيت {q} {p}", "نحب نشري {q} {p}", "ابعثلي {q} {p} {m}", "جيبلي {q} {p} الله يخليك", "ديرلي {q} {p} {m} نخلص كي توصل", "حاب {q} {p} برك", "سجلني {q} {p} {m}"],
    "ar": ["أريد {q} {p}", "أرجو إرسال {q} {p} {m}", "أحتاج إلى {q} {p}", "نطلب {q} {p} {m} للمحل", "من فضلك احجز {q} {p}"],
    "fr": ["Je voudrais {q} {p} {m}", "Envoyez-moi {q} {p}", "Il me faut {q} {p} svp", "Merci de réserver {q} {p} {m}"],
    "en": ["I'd like {q} {p} {m}", "Please send {q} {p}", "We need {q} {p} for the shop", "Reserve {q} {p} {m} for me"],
}


def orders(n=1600):
    eval_texts = set()
    for f in ("quantities.jsonl", "order_lists.jsonl"):
        for line in open(os.path.join(ROOT, "eval", "sets", f), encoding="utf-8"):
            eval_texts.add(json.loads(line)["text"])
    out, seen = [], set()
    while len(out) < n:
        lang = rng.choice(["ar-dz", "ar-dz", "ar", "fr", "en"])
        q = rng.choice([q for q in NUM_WORDS[lang]] + [rng.randint(2, 40)])
        sing, plur, dual = rng.choice(PRODUCTS[lang])
        m = rng.choice(MODELS) if rng.random() < 0.5 else ""
        if isinstance(q, int) and q in NUM_WORDS[lang] and rng.random() < 0.7:
            if q == 2 and dual and rng.random() < 0.5:
                qs, p = "", dual
            else:
                qs, p = rng.choice(NUM_WORDS[lang][q]), (sing if q == 1 else plur)
        else:
            qs, p = str(q), (sing if q == 1 else plur)
        if q == 1 and lang.startswith("ar") and rng.random() < 0.4:
            qs, p = "", f"{sing} {rng.choice(NUM_WORDS[lang][1])}"
        text = re.sub(r"\s+", " ", rng.choice(FRAMES[lang]).format(q=qs, p=p, m=m)).strip()
        if text in seen or text in eval_texts:
            continue
        seen.add(text)
        out.append({"group": f"qty-{len(out)}", "source": "orders_synthetic", "task": "quantity",
                    "messages": [{"role": "user", "content": QTY_PROMPT.format(text=text)}, {"role": "assistant", "content": str(q)}]})
    return out


def main():
    out_dir = sys.argv[1]
    os.makedirs(out_dir, exist_ok=True)
    from lora_v2 import multilingual, normalize_labels
    listings = kml() + training_txt() + crm()
    # Version 2: one label set (listing-rules) everywhere, plus French / English / Arabic
    # listings generated from the real records' fields.
    for d in listings:
        d["messages"][1]["content"] = json.dumps(normalize_labels(json.loads(d["messages"][1]["content"])), ensure_ascii=False)
    records = [json.loads(d["messages"][1]["content"]) for d in listings]
    generated = [listing_example(t, g, "multilingual_synthetic", f"ml-{i}") for i, (t, g, _lang) in enumerate(multilingual(records, 900))]
    data = listings + generated + orders()
    groups = sorted({d["group"] for d in data})
    rng.shuffle(groups)
    val_groups = set(groups[: len(groups) // 10])
    train = [d for d in data if d["group"] not in val_groups]
    val = [d for d in data if d["group"] in val_groups]
    rng.shuffle(train)
    for name, rows in (("train", train), ("val", val)):
        with open(os.path.join(out_dir, f"{name}.jsonl"), "w", encoding="utf-8") as f:
            for r in rows:
                f.write(json.dumps(r, ensure_ascii=False) + "\n")
    stats = {name: {s: sum(1 for r in rows if r["source"] == s) for s in sorted({r["source"] for r in data})} for name, rows in (("train", train), ("val", val))}
    json.dump(stats, open(os.path.join(out_dir, "stats.json"), "w"), indent=1)
    print(json.dumps(stats, indent=1))


if __name__ == "__main__":
    main()
