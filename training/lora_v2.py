"""Additions for the second LoRA version (terraflow-agency 2):

1. One label set: property type, status and deed mapped to the labels listing-rules
   uses, so the model's answers can be compared with the other readers.
2. Listings in French and English, and Arabic price forms, generated from the fields of
   the agency's real records (type, area, price, deed) with varied wording. Generated
   texts are marked source "multilingual_synthetic".

Used by build_lora_data.py.
"""

import json
import random

# ---- labels: training vocabulary -> listing-rules vocabulary --------------------------------

TYPE_MAP = {
    "أرض": "أرض", "أرض سكنية": "أرض", "أرض تجارية": "أرض", "قطعة أرض": "أرض",
    "أرض فلاحية": "مزرعة", "مزرعة": "مزرعة", "جنان": "مزرعة",
    "منزل": "منزل", "عمارة": "منزل", "دار": "منزل", "حوش": "منزل",
    "فيلا": "فيلا", "شقة": "شقة", "استوديو": "شقة", "دوبلكس": "شقة",
    "كركاس": "كركاس", "محل تجاري": "محل تجاري", "محل": "محل تجاري", "مكتب": "محل تجاري", "مبنى تجاري": "محل تجاري",
    "كراج": "كراج", "مستودع": "كراج", "مخزن": "كراج", "مبنى صناعي": "كراج",
}
STATUS_MAP = {"متوفر": "متوفر", "للكراء": "للإيجار", "للإيجار": "للإيجار", "مؤجر": "للإيجار", "مباع": "مباع", "غير متوفر": "مباع",
              "مبادلة": "مبادلة", "قيد البيع": "متوفر", "متوفر أو للكراء": "متوفر"}
DEED_MAP = {"acte_notarie": "acte_notarie", "livret_foncier": "livret_foncier", "acte_sous_seing_prive": "acte_sous_seing_prive",
            "عقد مسجل": "acte_notarie", "عقد بوتكي": "acte_notarie", "عقد مشهر": "acte_notarie", "عقد ملكية": "acte_notarie", "عقد موثق": "acte_notarie",
            "دفتر عقاري": "livret_foncier", "عقد عرفي": "acte_sous_seing_prive"}


def normalize_labels(t):
    """Map a target to the listing-rules label set; unknown labels become null."""
    t = dict(t)
    if t.get("property_type") is not None:
        t["property_type"] = TYPE_MAP.get(t["property_type"])
    if t.get("status") is not None:
        t["status"] = STATUS_MAP.get(t["status"])
    if t.get("deed_type") is not None:
        t["deed_type"] = DEED_MAP.get(t["deed_type"])
    return t


# ---- multilingual listings from real fields ---------------------------------------------------

FR_TYPE = {"أرض": ["Terrain", "Lot de terrain", "Terrain à bâtir"], "منزل": ["Maison", "Maison individuelle"], "مزرعة": ["Terrain agricole", "Ferme"],
           "فيلا": ["Villa", "Belle villa"], "شقة": ["Appartement F3", "Appartement F4", "Duplex", "Studio"], "كركاس": ["Carcasse", "Bâtisse en carcasse"],
           "محل تجاري": ["Local commercial", "Magasin"], "كراج": ["Garage", "Hangar", "Dépôt"]}
EN_TYPE = {"أرض": ["Plot of land", "Building land"], "منزل": ["House", "Family house"], "مزرعة": ["Farmland", "Farm"], "فيلا": ["Villa"],
           "شقة": ["Apartment", "Flat"], "كركاس": ["Unfinished building (carcass)"], "محل تجاري": ["Shop", "Commercial unit"], "كراج": ["Garage", "Warehouse"]}
AR_TYPE = {"أرض": ["قطعة أرض", "أرض"], "منزل": ["منزل", "دار"], "مزرعة": ["أرض فلاحية", "مزرعة"], "فيلا": ["فيلا"], "شقة": ["شقة", "شقة F3"],
           "كركاس": ["كركاس"], "محل تجاري": ["محل تجاري"], "كراج": ["كراج", "مستودع"]}
FR_DEED = {"acte_notarie": ["acte notarié", "acte enregistré"], "livret_foncier": ["livret foncier"], "acte_sous_seing_prive": ["acte sous seing privé"]}
EN_DEED = {"acte_notarie": ["notarised deed"], "livret_foncier": ["land register certificate (livret foncier)"], "acte_sous_seing_prive": ["private deed"]}
AR_DEED = {"acte_notarie": ["عقد موثق", "عقد مسجل"], "livret_foncier": ["دفتر عقاري"], "acte_sous_seing_prive": ["عقد عرفي"]}
FR_PLACES = ["Ghardaïa", "Oran", "Alger", "Blida", "Sétif", "Tlemcen", "Béjaïa", "Annaba", "Constantine", "Tipaza", "Ouargla", "Biskra", "Boumerdès", "Médéa"]
AR_PLACES = ["غرداية", "وهران", "الجزائر العاصمة", "البليدة", "سطيف", "تلمسان", "بجاية", "عنابة", "قسنطينة", "تيبازة", "ورقلة", "بسكرة"]


def fr_price(pim, rng):
    if pim >= 1000:
        b, m = divmod(int(round(pim)), 1000)
        if m == 0:
            return rng.choice([f"{b} milliard{'s' if b > 1 else ''}", f"{b * 10_000_000:,} DA".replace(",", " ")])
        return rng.choice([f"{b},{str(m).rstrip('0') if m % 100 == 0 else m // 10} milliards" if m % 100 == 0 else f"{b} milliard{'s' if b > 1 else ''} {m} millions",
                           f"{b} milliard{'s' if b > 1 else ''} {m} millions"])
    return f"{int(pim)} millions"


def ar_price(pim, rng):
    if pim >= 1000:
        b, m = divmod(int(round(pim)), 1000)
        word = "مليار" if b == 1 else f"{b} مليار"
        if m == 0:
            return rng.choice([word, f"{b} مليار"])
        if m == 500:
            return rng.choice([f"{word} ونص", f"{word} و500 مليون", f"{b}.5 مليار"])
        return rng.choice([f"{word} و{m} مليون", f"{word} و {m}"])
    return f"{int(pim)} مليون"


def multilingual(records, n, seed=20261120):
    """records: listing targets (rules labels) with a type; returns (text, target, lang)."""
    rng = random.Random(seed)
    usable = [r for r in records if r.get("property_type")]
    out = []
    for i in range(n):
        r = rng.choice(usable)
        lang = rng.choices(["fr", "en", "ar"], [0.5, 0.25, 0.25])[0]
        typ, deed = r["property_type"], r.get("deed_type")
        area = r.get("area_m2") or rng.choice([80, 120, 150, 200, 250, 300, 400, 500])
        pim = r.get("price_in_million") or rng.choice([None, 350, 900, 1200, 1500, 2500, 3500])
        rent = rng.random() < 0.12 and typ in ("شقة", "منزل", "محل تجاري", "كراج", "فيلا")
        status = "للإيجار" if rent else "متوفر"
        if rent and pim:
            pim = rng.choice([3, 4, 5, 6, 8, 12, 15])
        if lang == "fr":
            place = rng.choice(FR_PLACES)
            parts = [f"{rng.choice(FR_TYPE[typ])} {'à louer' if rent else 'à vendre'} à {place}", f"{area} m²"]
            if deed in FR_DEED:
                parts.append(rng.choice(FR_DEED[deed]))
            if pim:
                parts.append(f"prix {fr_price(pim, rng)}" + (" par mois" if rent else ""))
            rng.shuffle(parts[1:])
        elif lang == "en":
            place = rng.choice(FR_PLACES)
            parts = [f"{rng.choice(EN_TYPE[typ])} {'for rent' if rent else 'for sale'} in {place}", f"{area} m2"]
            if deed in EN_DEED:
                parts.append(rng.choice(EN_DEED[deed]))
            if pim:
                parts.append(f"asking {int(pim)} million" if pim < 1000 else f"asking {pim / 1000:g} billion")
        else:
            place = rng.choice(AR_PLACES)
            parts = [f"{rng.choice(AR_TYPE[typ])} {'للكراء' if rent else 'للبيع'} في {place}", f"المساحة {area} متر"]
            if deed in AR_DEED:
                parts.append(rng.choice(AR_DEED[deed]))
            if pim:
                parts.append(f"السعر {ar_price(pim, rng)}" + (" للشهر" if rent else ""))
        sep = rng.choice([", ", "\n", " - ", "، " if lang == "ar" else ", "])
        text = sep.join(parts)
        tgt = {"property_type": typ, "status": status, "deed_type": deed if deed in FR_DEED else None, "location": place,
               "area_m2": area, "price_in_million": pim, "price_per_meter": None, "phone": None}
        out.append((text, tgt, lang))
    return out


if __name__ == "__main__":
    demo = multilingual([{"property_type": "فيلا", "deed_type": "acte_notarie", "area_m2": 300, "price_in_million": 3500}], 6)
    for t, g, l in demo:
        print(l, "|", t, "|", json.dumps(g, ensure_ascii=False))
