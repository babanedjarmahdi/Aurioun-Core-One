"""Build the place table of listing-rules 2.1.0 (experts-src/listing-rules-native/assets/places.json).

Sources:
- the official list of 58 wilayas and 1,541 communes (Arabic and French names), from
  github.com/othmanus/algeria-cities `json/algeria_cities.json` (no license file in that
  repository; the content is the public administrative division), downloaded 2026-11-18,
  sha256 bfac0ec846c5b7074c380470196ff7ba30c8199a91cd0a94a019762f8f45b437;
- the aliases and neighbourhoods of listing-rules 1.x (src/gazetteer.json);
- the key areas the 1.x engine checked first, as neighbourhoods with their wilaya.

    python training/build_places.py --cities training/data/external/algeria-cities/algeria_cities.json
"""

import argparse
import hashlib
import json
import os
import re
import unicodedata

HERE = os.path.dirname(os.path.abspath(__file__))
CRATE = os.path.join(HERE, "..", "experts-src", "listing-rules-native")

# Names that are also first names or everyday words in listings: they count as places only
# after a location cue (في، بلدية، ناحية...) or next to another place. Chosen from whole-word
# matches on 5,379 local listing texts and Arabic usage (e.g. "لا تنس", "يوم الخميس").
NEEDS_CUE = {
    # first names / family names
    "مراد", "حسين", "سفيان", "خليل", "سليم", "حجاج", "بلعربي", "بن يعقوب", "عزيز", "اعمر", "صدوق", "جلال", "عمير",
    "حنيف", "زكري", "حمري", "لحمر", "مسعد", "مصدق", "عمال", "يوب",
    # everyday words
    "مفتاح", "بنيان", "ايجار", "جامعه", "عوف", "الحوش", "تنس", "الخميس", "الاربعاء", "سور", "يسر", "شير", "العش", "الشط",
    "توجه", "جواب", "شلال", "خضره", "مقلع", "البرج", "القعده", "سالي", "جنات", "دويس", "غروس", "مجبر", "منعه", "صبره",
    "ديره", "شرفه", "قلال", "الحاسي", "المرسي", "العقله", "الحمام", "السوق", "الواد", "العين", "المحمديه", "الامير", "الحمراء",
    "النصر", "الرحمه", "السلام", "الفتح", "البيض", "الوادي", "عين", "حاسي", "الساحل", "الكاف", "الغابه", "الحجر",
}

# Key areas the 1.x engine checked before its gazetteer that are not communes in the
# official list: neighbourhoods / sub-areas with their wilaya code.
EXTRA_NEIGHBORHOODS = {
    "مرافال": "31", "حي النخيل": "31", "ايستو": "31", "عقيد لطفي": "31", "حي الصديقية": "31", "سان بيار": "31",
    "علي منجلي": "25", "بوصوف": "25", "سيدي مبروك": "25", "الزواغي": "25", "الدقسي": "25",
    "الهضاب": "19", "حي الشيمينو": "19", "حي المعبودة": "19",
    "إمامة": "13", "حي الكيفان": "13", "حي أبو تشفين": "13",
    "حي سيبوس": "23", "واد القبة": "23", "حي السلسلة": "23", "السهل الغربي": "23",
    "مليكة العليا": "47", "قصر غرداية": "47", "وادي ميزاب": "47", "حي البدر": "16",
}
WILAYA_CANONICAL = {"16": "الجزائر العاصمة"}  # the label the listing data uses
WILAYA_ALIASES = {"16": ["الجزائر", "العاصمة", "alger", "algiers", "dzair"], "31": ["oran"], "25": ["constantine"]}


def norm(s):
    """Same normalisation as the engine: diacritics and tatweel removed, alif / taa marbuta /
    alif maksura unified, spaces collapsed, lower case, Latin accents removed."""
    s = re.sub("[ً-ْـ]", "", s)
    s = re.sub("[أإآٱ]", "ا", s).replace("ة", "ه").replace("ى", "ي")
    s = "".join(c for c in unicodedata.normalize("NFD", s) if not ("̀" <= c <= "ͯ"))
    s = re.sub(r"[^\w\s]", " ", s.lower())
    return " ".join(s.split())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cities", required=True)
    ap.add_argument("--out", default=os.path.join(CRATE, "assets", "places.json"))
    a = ap.parse_args()
    raw = open(a.cities, "rb").read()
    rows = json.loads(raw.decode("utf-8"))
    old = json.load(open(os.path.join(CRATE, "src", "gazetteer.json"), encoding="utf-8"))

    wilayas = {}
    for r in rows:
        code = r["wilaya_code"].strip()
        name = WILAYA_CANONICAL.get(code, r["wilaya_name"].strip())
        wilayas.setdefault(code, {"code": code, "name_ar": name, "name_fr": r["wilaya_name_ascii"].strip(),
                                  "aliases": sorted({r["wilaya_name"].strip(), *WILAYA_ALIASES.get(code, [])} - {name})})
    # 1.x communes matched to the official ones by Arabic or French name; their names and
    # aliases are kept as aliases ("بنورة" -> "بونورة"). Unmatched ones (not communes in the
    # official division, e.g. "بني يزقن") become neighbourhoods.
    official = {}
    for r in rows:
        code = r["wilaya_code"].strip()
        official[(code, norm(r["commune_name"].split("(")[0]))] = official[(code, norm(r["commune_name_ascii"]))] = (code, r["commune_name"].split("(")[0].strip())
    old_aliases, old_unmatched = {}, []
    for c in old["communes"]:
        key = official.get((c["wilaya_code"], norm(c["name_ar"]))) or official.get((c["wilaya_code"], norm(c["name_fr"])))
        if key:
            old_aliases.setdefault(key, set()).update(c["aliases"] + [c["name_ar"], c["name_fr"]])
        else:
            old_unmatched.append(c)
    communes = []
    for r in rows:
        code, name = r["wilaya_code"].strip(), r["commune_name"].split("(")[0].strip()
        if not name:
            continue
        aliases = sorted(old_aliases.get((code, name), set()) - {name, r["commune_name_ascii"].strip()})
        communes.append({"wilaya_code": code, "name_ar": name, "name_fr": r["commune_name_ascii"].strip(), "aliases": aliases,
                         "needs_cue": norm(name) in NEEDS_CUE or len(norm(name).replace(" ", "")) <= 3})
    known = {norm(c["name_ar"]) for c in communes} | {norm(w["name_ar"]) for w in wilayas.values()}
    neighborhoods = [{"name_ar": n["canonical"], "aliases": sorted(set(n["aliases"]) - {n["canonical"]}), "wilaya_code": n["wilaya_code"]}
                     for n in old["neighborhoods"]]
    for c in old_unmatched:
        neighborhoods.append({"name_ar": c["name_ar"], "aliases": sorted(set(c["aliases"] + [c["name_fr"]]) - {c["name_ar"]}), "wilaya_code": c["wilaya_code"]})
    have = {norm(n["name_ar"]) for n in neighborhoods}
    for name, code in EXTRA_NEIGHBORHOODS.items():
        if norm(name) not in known and norm(name) not in have:
            neighborhoods.append({"name_ar": name, "aliases": [], "wilaya_code": code})
    out = {
        "source": "github.com/othmanus/algeria-cities json/algeria_cities.json (official division); listing-rules 1.x gazetteer",
        "source_sha256": hashlib.sha256(raw).hexdigest(),
        "cues": ["في", "ب", "بلديه", "ناحيه", "حي", "مدينه", "ولايه", "دائره", "قرب", "بجانب", "منطقه", "طريق", "وسط", "قريب", "من", "الى",
                 "a", "à", "in", "near", "commune", "de", "a cote", "quartier", "cite", "wilaya"],
        "needs_cue": sorted(NEEDS_CUE),
        "wilayas": sorted(wilayas.values(), key=lambda w: w["code"]),
        "communes": communes,
        "neighborhoods": neighborhoods,
    }
    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    with open(a.out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)
        f.write("\n")
    print(json.dumps({"wilayas": len(wilayas), "communes": len(communes), "needs_cue": sum(c["needs_cue"] for c in communes),
                      "neighborhoods": len(neighborhoods), "out": a.out}, ensure_ascii=False))


if __name__ == "__main__":
    main()
