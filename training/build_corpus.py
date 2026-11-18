"""Build the Aurioun training corpus (Arabic, French, English) from the user's files.

    python training/build_corpus.py --training-data "<...>/Training Data" \
        --mlm-data <terraflow-mlm>/data --out training/data

Outputs (training/data/, git-ignored: it contains real names and phone numbers):

  listings_new.jsonl   listing records from the three files, labels mapped to the model's
                       vocabularies, with a `group` id so a listing and its reordered
                       copies always land in the same split
  intents.jsonl        request -> intent examples for the understanding model
  report.json          counts, label mappings and everything dropped, with reasons

Every record says whether it is real or synthetic. Nothing here is evaluated on data it
was generated from: the hand-written intent test set lives in intent_test_handwritten.jsonl
and is never mixed into training.
"""

import argparse
import collections
import hashlib
import json
import os
import random
import re
import sys

LANG_RE = (re.compile(r"[؀-ۿ]"), re.compile(r"[A-Za-zÀ-ÿ]"))

PROPERTY_MAP = {
    "أرض": "أرض", "ارض": "أرض", "أرض سكنية": "أرض", "أرض تجارية": "أرض", "قطعة أرض": "أرض",
    "أرض فلاحية": "مزرعة", "مزرعة": "مزرعة", "جنان": "مزرعة",
    "منزل": "منزل", "دار": "منزل", "حوش": "منزل",
    "فيلا": "فيلا",
    "شقة": "شقة", "استوديو": "شقة", "studio": "شقة",
    "محل تجاري": "محل تجاري", "محل": "محل تجاري",
    "كراج": "كراج", "مستودع": "كراج", "مخزن": "كراج", "هانغار": "كراج",
    "كركاس": "كركاس",
}
# Too rare or ambiguous to map onto the 8 classes; the label is dropped, the text kept.
PROPERTY_DROP = {"عمارة", "مبنى تجاري", "مبنى صناعي", "مكتب", "غير محدد"}

STATUS_MAP = {
    "متوفر": "متوفر", "للبيع": "متوفر", "قيد البيع": "متوفر",
    "للكراء": "للإيجار", "للإيجار": "للإيجار", "مؤجر": "للإيجار",
    "مبادلة": "مبادلة",
}
STATUS_DROP = {"مباع", "محجوز", "غير متوفر", "متوفر أو للكراء"}  # no class for these yet

DEED_MAP = {
    "acte_notarie": "acte_notarie", "عقد مسجل": "acte_notarie", "عقد مشهر": "acte_notarie",
    "عقد موثق": "acte_notarie", "عقد بوتكي": "acte_notarie", "عقد ملكية": "acte_notarie",
    "livret_foncier": "livret_foncier", "دفتر عقاري": "livret_foncier",
    "acte_sous_seing_prive": "acte_sous_seing_prive", "عقد عرفي": "acte_sous_seing_prive",
    "certificat_possession": "certificat_possession", "شهادة حيازة": "certificat_possession",
    "decision_attribution": "decision_attribution",
    "papier_timbre": "papier_timbre",
    "non_specifie": "non_specifie",
}
DEED_DROP = {"عقد امتياز", "تنازل"}


def lang_of(t):
    a, l = (len(r.findall(t)) for r in LANG_RE)
    if a == 0 and l == 0:
        return "none"
    if a >= 3 * max(l, 1) or (a and not l):
        return "ar"
    if l >= 3 * max(a, 1) or (l and not a):
        fr = len(re.findall(r"[éèêàçùôî]|\b(?:à|vendre|louer|prix|pièces|acte|terrain|maison|appartement|avec|le|la|les|de|du|des)\b", t, re.I))
        en = len(re.findall(r"\b(?:the|for|sale|rent|house|land|with|price|apartment|bedroom|of|and)\b", t, re.I))
        return "fr" if fr >= en else "en"
    return "mixed"


def norm_key(t):
    return re.sub(r"\s+", " ", t).strip().lower()


def mapped(value, table, drop, dropped, field):
    if value is None:
        return None
    v = str(value).strip()
    if v in table:
        return table[v]
    dropped[field][v if v in drop else f"(unknown) {v}"] += 1
    return None


def listings(td, dropped):
    out = []
    # 1. KML-based cases: originals + reordered copies share the placemark index as group.
    with open(os.path.join(td, "terraflow_kml_based_1000_cases.jsonl"), encoding="utf-8") as f:
        for line in f:
            r = json.loads(line)
            e = r["expected"]
            out.append({
                "id": r["id"], "group": f"kml-{r['source_placemark_index']}", "text": r["input"],
                "source": "kml_1000", "synthetic": r["case_type"] != "source_text_sanitized",
                "labels": {
                    "property_type": mapped(e.get("property_type"), PROPERTY_MAP, PROPERTY_DROP, dropped, "property_type"),
                    "status": mapped(e.get("status"), STATUS_MAP, STATUS_DROP, dropped, "status"),
                    "deed_type": mapped(e.get("deed_type"), DEED_MAP, DEED_DROP, dropped, "deed_type"),
                    "area_m2": e.get("area_m2"), "price_in_million": e.get("price_in_million"),
                },
            })
    # 2. Training data.txt: 200 TF-SYN synthetic + 44 written examples.
    with open(os.path.join(td, "Training data.txt"), encoding="utf-8") as f:
        for i, line in enumerate(l for l in f if l.strip()):
            r = json.loads(line)
            e = r.get("expected") or r.get("target") or {}
            text = r.get("input") or r.get("text")
            rid = r.get("id") or f"TXT-{i:03d}"
            out.append({
                "id": rid, "group": f"txt-{rid}", "text": text, "source": "training_data_txt",
                "synthetic": rid.startswith("TF-SYN"),
                "labels": {
                    "property_type": mapped(e.get("property_type"), PROPERTY_MAP, PROPERTY_DROP, dropped, "property_type"),
                    "status": mapped(e.get("status"), STATUS_MAP, STATUS_DROP, dropped, "status"),
                    "deed_type": mapped(e.get("deed_type"), DEED_MAP, DEED_DROP, dropped, "deed_type"),
                    "area_m2": e.get("area_m2"), "price_in_million": e.get("price_in_million"),
                },
            })
    return out


def read_xlsx(path):
    """{sheet name: [row tuples]} using only the standard library (an .xlsx file is zipped
    XML). Values as openpyxl gives them with data_only=True for the cell types used here:
    shared / inline strings, numbers (integral ones as int), booleans; rows padded to the
    sheet's width."""
    import zipfile
    import xml.etree.ElementTree as ET

    m = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
    rel = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
    z = zipfile.ZipFile(path)

    def text(node):
        direct = node.find(f"{m}t")
        if direct is not None:
            return direct.text or ""
        return "".join(t.text or "" for r in node.findall(f"{m}r") for t in r.findall(f"{m}t"))

    shared = [text(si) for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall(f"{m}si")] if "xl/sharedStrings.xml" in z.namelist() else []
    targets = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}

    def col_index(ref):
        n = 0
        for ch in ref:
            if not ch.isalpha():
                break
            n = n * 26 + ord(ch.upper()) - 64
        return n - 1

    sheets = {}
    for sh in ET.fromstring(z.read("xl/workbook.xml")).find(f"{m}sheets"):
        t = targets[sh.get(f"{rel}id")]
        part = t.lstrip("/") if t.startswith("/") else "xl/" + t
        rows = []
        for row in ET.fromstring(z.read(part)).iter(f"{m}row"):
            cells = {}
            for c in row.findall(f"{m}c"):
                kind, v = c.get("t"), c.find(f"{m}v")
                if kind == "s":
                    val = shared[int(v.text)]
                elif kind == "inlineStr":
                    val = text(c.find(f"{m}is"))
                elif v is None:
                    val = None
                elif kind == "b":
                    val = v.text == "1"
                elif kind in ("str", "e"):
                    val = v.text
                else:
                    num = float(v.text)
                    val = int(num) if num.is_integer() else num
                cells[col_index(c.get("r"))] = val
            rows.append(cells)
        width = max((max(r) + 1 for r in rows if r), default=0)
        sheets[sh.get("name")] = [tuple(r.get(i) for i in range(width)) for r in rows]
    return sheets


def load_sheets(path):
    try:
        import openpyxl
    except ImportError:
        return read_xlsx(path)
    wb = openpyxl.load_workbook(path, read_only=True, data_only=True)
    return {ws.title: list(ws.iter_rows(values_only=True)) for ws in wb.worksheets}


def crm(td):
    """Real CRM rows: property notes (listing text) and client requests (search intents)."""
    wb = load_sheets(os.path.join(td, "CRM_GPT_Immobilier_Employees_V8_10_2_2.xlsx"))
    props, requests = [], []
    rows = wb["العقارات"]
    head = [str(h).strip() if h else "" for h in rows[0]]
    col = {h: i for i, h in enumerate(head)}
    for r in rows[1:]:
        note = r[col["ملاحظات"]] if "ملاحظات" in col else None
        if not note:
            continue
        text = str(note).split("|", 1)[-1].strip()  # "المالك: X | <listing text>": drop the owner's name
        if len(text) < 6:
            continue
        props.append({"id": f"CRM-{r[col['معرف العقار']]}", "text": text,
                      "property_type": r[col["نوع العقار"]], "status": r[col["حالة العقار"]]})
    for sheet, text_cols in (("العملاء", ["النوع المطلوب", "الموقع المفضل", "تفاصيل الطلب"]), ("المتابعة اليومية", ["ملاحظات المتابعة"])):
        rows = wb[sheet]
        head = [str(h).strip() if h else "" for h in rows[0]]
        for r in rows[1:]:
            parts = [str(r[head.index(c)]).strip() for c in text_cols if c in head and r[head.index(c)] not in (None, "")]
            if parts:
                requests.append(" ".join(parts))
    return props, requests


# ------------------------------------------------------------------ intent templates
TYPES = {
    "ar": ["منزل", "فيلا", "شقة", "قطعة أرض", "محل تجاري", "مزرعة", "كراج", "شقة F3", "دار"],
    "fr": ["une maison", "une villa", "un appartement", "un F3", "un terrain", "un local commercial", "une ferme", "un garage"],
    "en": ["a house", "a villa", "an apartment", "a flat", "a plot of land", "a shop", "a farm", "a garage"],
}
PLACES = ["غرداية", "بني يزقن", "بنورة", "صالوحة", "وهران", "قسنطينة", "الجزائر العاصمة", "ورقلة", "متليلي", "العطف"]
PLACES_LAT = ["Ghardaïa", "Oran", "Alger", "Constantine", "Ouargla", "Béni Isguen", "Metlili", "Bounoura", "Tlemcen", "Sétif"]
# Subjects of notes (deliberately not "installments", which the question test set uses).
TOPICS = {
    "ar": ["السعر", "القرض البنكي", "موعد الزيارة", "تخفيض السعر", "الوثائق", "حقوق الموثق", "العربون"],
    "fr": ["le prix", "le crédit bancaire", "la date de visite", "une baisse de prix", "les papiers", "les frais de notaire", "l'acompte"],
    "en": ["the price", "a bank loan", "the visit date", "a price cut", "the paperwork", "the notary fees", "the deposit"],
}
NAMES = ["أحمد", "محمد", "صالح", "عمر", "يوسف", "Karim", "Ahmed", "Sofiane", "Yacine", "Nadia"]


def fill(rng, tpl, lang):
    places = PLACES if lang == "ar" else PLACES_LAT
    return (tpl.replace("{T}", rng.choice(TYPES[lang])).replace("{P}", rng.choice(places))
            .replace("{N}", str(rng.choice([60, 80, 90, 120, 150, 200, 250, 300, 400, 500])))
            .replace("{M}", str(rng.choice([350, 600, 900, 1200, 1500, 2500])))
            .replace("{A}", str(rng.randint(2, 999))).replace("{B}", str(rng.randint(2, 99)))
            .replace("{NAME}", rng.choice(NAMES)).replace("{X}", rng.choice(TOPICS[lang])))


TEMPLATES = {
    "property.search": {
        "ar": ["أبحث عن {T} في {P}", "عندك {T} في {P}؟", "نحوس على {T} في {P} حوالي {N} متر", "زبون يريد {T} في {P} بميزانية {M} مليون",
               "واش كاين {T} للبيع في {P}", "حاب نشري {T} قريب من {P}", "أريد {T} للكراء في {P}", "هل لديكم {T} بمساحة {N} متر؟",
               "عميل يبحث عن {T} لا تتجاوز {M} مليون", "نحب {T} فيها {B} غرف في {P}"],
        "fr": ["Je cherche {T} à {P}", "Avez-vous {T} à {P} ?", "Un client veut {T} à {P} avec un budget de {M} millions",
               "Je voudrais louer {T} à {P}", "Y a-t-il {T} de {N} m² à vendre à {P} ?", "Je souhaite acheter {T} près de {P}",
               "Recherche {T} à {P}, budget maximum {M} millions", "Est-ce que vous avez {T} disponible ?"],
        "en": ["I'm looking for {T} in {P}", "Do you have {T} in {P}?", "A client wants {T} in {P} with a budget of {M} million",
               "I want to rent {T} in {P}", "Is there {T} of {N} square meters for sale in {P}?", "I would like to buy {T} near {P}",
               "Searching for {T} in {P}, max budget {M} million", "Any {T} available right now?"],
    },
    "calculate": {
        "ar": ["احسب {A} + {B}", "كم يساوي {A} × {B}", "احسب ({A} + {B}) / {B}", "كم {A} ناقص {B}", "{A} * {B}", "احسب {B}% من {A}"],
        "fr": ["Calcule {A} + {B}", "Combien font {A} fois {B} ?", "Calcule ({A} + {B}) / {B}", "{A} - {B} = ?", "Combien fait {B}% de {A} ?"],
        "en": ["Calculate {A} + {B}", "What is {A} times {B}?", "Compute ({A} + {B}) / {B}", "{A} - {B} = ?", "What is {B}% of {A}?"],
    },
    "memory.remember": {
        "ar": ["تذكر أن {NAME} يريد {T} في {P}", "احفظ هذه الملاحظة: {NAME} سيتصل غداً", "سجل أن الزبون {NAME} مهتم ب{T}",
               "دون عندك أن {NAME} ميزانيته {M} مليون", "لا تنس أن موعد {NAME} يوم الأحد"],
        "fr": ["Souviens-toi que {NAME} veut {T} à {P}", "Note que {NAME} rappellera demain", "Retiens que le client {NAME} a un budget de {M} millions",
               "Mémorise : rendez-vous avec {NAME} dimanche", "N'oublie pas que {NAME} préfère {P}"],
        "en": ["Remember that {NAME} wants {T} in {P}", "Note that {NAME} will call back tomorrow", "Keep in mind that {NAME}'s budget is {M} million",
               "Save this: meeting with {NAME} on Sunday", "Don't forget that {NAME} prefers {P}"],
    },
    "memory.recall": {
        "ar": ["ماذا تعرف عن {NAME}؟", "ماذا قلت لك عن {P}؟", "ذكرني بملاحظات {NAME}", "ابحث في الذاكرة عن {P}", "شنو سجلنا على {NAME}؟"],
        "fr": ["Que sais-tu sur {NAME} ?", "Qu'est-ce que je t'ai dit à propos de {P} ?", "Rappelle-moi les notes sur {NAME}", "Cherche dans la mémoire : {P}"],
        "en": ["What do you know about {NAME}?", "What did I tell you about {P}?", "Remind me of the notes on {NAME}", "Search memory for {P}"],
    },
    "help": {
        "ar": ["ماذا تستطيع أن تفعل؟", "ما هي قدراتك؟", "كيف أستعملك؟", "مساعدة", "واش تقدر دير؟", "ما هي الخدمات المتوفرة؟",
               "اشرح لي كيف تعمل", "ما الذي يمكنني أن أطلبه منك؟", "عاوني نفهم واش تخدم", "ما هي الأوامر المتاحة؟", "دلني على طريقة الاستعمال",
               "هل يمكنك مساعدتي؟ ماذا تعرف أن تفعل", "قائمة القدرات من فضلك"],
        "fr": ["Que peux-tu faire ?", "Quelles sont tes capacités ?", "Comment t'utiliser ?", "Aide", "Qu'est-ce que tu sais faire ?",
               "Explique-moi comment tu fonctionnes", "Quelles commandes sont disponibles ?", "Tu peux m'aider ? Que sais-tu faire",
               "Montre-moi la liste de tes fonctions", "Comment est-ce que je peux t'utiliser pour mon agence ?"],
        "en": ["What can you do?", "What are your capabilities?", "How do I use you?", "Help", "What services do you offer?",
               "Explain how you work", "Which commands are available?", "Can you help me? What do you know how to do",
               "Show me the list of features", "How can I use you for my agency?"],
    },
    "greeting": {
        "ar": ["السلام عليكم", "مرحبا", "صباح الخير", "مساء الخير", "أهلا", "واش راك", "شكرا", "بارك الله فيك", "أهلا وسهلا", "صحة",
               "يعطيك الصحة", "كيف حالك؟", "تصبح على خير", "مع السلامة", "شكرا جزيلا على المساعدة"],
        "fr": ["Bonjour", "Salut", "Bonsoir", "Merci beaucoup", "Comment ça va ?", "Coucou", "Bonne journée", "Au revoir", "Merci pour ton aide",
               "Salut, ça va ?", "Bonne nuit", "À bientôt"],
        "en": ["Hello", "Hi there", "Good morning", "Thanks a lot", "How are you?", "Good evening", "Have a nice day", "Goodbye",
               "Thank you for your help", "Hey, how's it going?", "Good night", "See you soon"],
    },
    "out_of_scope": {
        "ar": ["ما هو الطقس غداً؟", "احك لي نكتة", "من فاز بالمباراة أمس؟", "اكتب لي قصيدة", "ترجم هذا النص إلى الألمانية", "ما هي عاصمة اليابان؟",
               "كيف أطبخ الكسكس؟", "اكتب لي كود بايثون", "ما رأيك في السياسة؟", "شنو أحسن فيلم هاد العام؟", "كم عمر الأرض؟",
               "اقترح لي اسماً لقطتي", "ما هو سعر الذهب اليوم؟", "علمني اللغة الصينية", "من هو رئيس فرنسا؟", "اكتب لي رسالة حب",
               "كيف أصلح الحاسوب؟", "ما هي نتيجة مباراة الجزائر؟"],
        "fr": ["Quel temps fera-t-il demain ?", "Raconte-moi une blague", "Qui a gagné le match hier ?", "Écris-moi un poème", "Quelle est la capitale du Japon ?",
               "Comment préparer un couscous ?", "Écris un programme en Python", "Que penses-tu de la politique ?", "Quel âge a la Terre ?",
               "Propose un nom pour mon chat", "Quel est le prix de l'or aujourd'hui ?", "Apprends-moi le chinois", "Comment réparer mon ordinateur ?",
               "Résume ce livre pour moi"],
        "en": ["What's the weather tomorrow?", "Tell me a joke", "Who won the game yesterday?", "Write me a poem", "What is the capital of Japan?",
               "How do I cook couscous?", "Write a Python program", "What do you think about politics?", "How old is the Earth?",
               "Suggest a name for my cat", "What is the gold price today?", "Teach me Chinese", "How do I fix my computer?",
               "Summarize this book for me"],
    },
    "listing.analyze": {
        "en": ["{T} for sale in {P}, {N} m², price {M} million, notarized deed", "For rent: {T} in {P}, {N} square meters",
               "{T} for sale, {N} sqm, {B} rooms, land registry book, asking {M} million", "Selling {T} in {P} with title deed, {N} m2",
               "{T} {N}m2 in {P} for exchange", "Spacious {T} for sale near {P}, {N} m², call 0770123456"],
        "fr": ["{T} à vendre à {P}, {N} m², prix {M} millions, acte notarié", "À louer : {T} à {P}, {N} m²",
               "Vends {T} {N} m2 avec livret foncier, {B} pièces, {M} millions", "{T} à {P}, {N} m², acte sous seing privé, prix à débattre",
               "{T} disponible pour échange à {P}, {N} m²", "Particulier vend {T} à {P}, {N} m², tél 0661998877"],
    },
}


# Darija / everyday Arabic: seller vs buyer phrasing is the hard distinction.
EXTRA_TEMPLATES = {
    "property.search": {"ar": [
        "نحوس على {T} في {P}", "راني نقلب على {T} قريبة من {P}", "خويا يحوس على {T} ما يفوتش {M} مليون",
        "واش عندكم {T} للكراء؟", "حاب نكري {T} في {P}", "زبونة تحب {T} قريبة من المدرسة", "نسحق {T} في {P}",
        "عندك شي {T} في {P}؟", "أحتاج {T} لعائلتي في {P}", "نبغي {T} بثمن معقول في {P}", "عميل مهتم بشراء {T} في {P}",
        "صاحبي باغي يشري {T} بميزانية {M} مليون", "هل يوجد {T} متاح في {P}؟", "دلني على {T} للبيع في {P}"]},
    "listing.analyze": {"ar": [
        "عندي {T} في {P} {N} متر نبيعها ب{M} مليون", "عندنا {T} للبيع في {P}", "نبيع {T} {N}م عقد مسجل",
        "{T} للكراء في {P} بالشهر", "متوفر {T} في {P} المساحة {N} متر", "للبيع {T} في {P} السعر {M} مليون قابل للتفاوض",
        "نكري {T} في {P} فيها {B} غرف", "بيع {T} في {P} مع دفتر عقاري", "{T} {N}م في {P} طالب {M} مليون",
        "عرض: {T} في {P} بمساحة {N} متر مربع", "مالك يبيع {T} في {P} الثمن {M} مليون"]},
    "memory.remember": {"ar": [
        "دير في بالك {NAME} يحب {P}", "سجل ملاحظة: {NAME} يفضل {T}", "خلي في بالك {NAME} يعيط غدوة",
        "احفظ أن {NAME} مسافر هذا الأسبوع", "دون أن موعد {NAME} تأجل", "اكتب عندك {NAME} وافق على السعر"]},
    "memory.recall": {"ar": [
        "ذكرني واش قالي {NAME}", "شنو الملاحظات على {P}؟", "واش كتبنا على {NAME}؟", "ابحث في ملاحظاتي عن {NAME}",
        "هل سجلت شيئاً عن {P}؟"]},
    "help": {"ar": ["شنو تعرف تدير؟", "واش هي الخدمات تاعك؟", "فهمني كيفاش نخدم بيك", "واش نقدر نطلب منك؟",
                    "اعطيني فكرة على واش تقدر دير"],
             "fr": ["Qu'est-ce que tu proposes comme services ?", "Explique-moi ce que je peux faire avec toi"],
             "en": ["Tell me what you are able to do", "What sort of things can I ask you?"]},
    "out_of_scope": {"ar": ["شكون يربح الماتش اليوم؟", "كيفاش نطيب الشخشوخة؟", "واش هو أحسن هاتف؟", "قولي نكتة",
                            "كيف أتعلم البرمجة؟", "ما هي أطول سلسلة جبال في العالم؟", "اكتب لي أغنية"],
                     "fr": ["Quelle équipe va gagner le championnat ?", "Comment apprendre à coder ?", "Écris une chanson"],
                     "en": ["Which team will win the league?", "How do I learn to code?", "Write a song for me"]},
    "property.search_fr_en": {},
}

# Recall asked as a plain question about a stored fact, without a recall verb ("did X
# agree...?"). Added 2026-11-18 after the question test set (intent_test3_questions.jsonl,
# written first) showed 3/18 correct. The wording avoids that set's sentences.
QUESTION_RECALL = {
    "fr": ["Est-ce que {NAME} a accepté {X} ?", "{NAME} a-t-il confirmé la visite ?", "Le propriétaire à {P} est-il d'accord pour {X} ?",
           "C'est quand déjà la visite avec {NAME} ?", "Combien voulait mettre {NAME} déjà ?", "Qu'avait demandé {NAME} pour {T} ?",
           "{NAME} préférait quel quartier ?", "Le client de {P} voulait combien de pièces ?", "Est-ce que le vendeur à {P} négocie encore ?",
           "Tu te rappelles si {NAME} veut acheter ou louer ?", "Qu'a dit {NAME} au sujet de {X} ?", "Qui s'intéressait à {T} à {P} ?"],
    "en": ["Did {NAME} accept {X}?", "Has {NAME} confirmed the visit?", "Is the owner in {P} okay with {X}?",
           "When was the visit with {NAME} planned?", "How much did {NAME} want to spend?", "Which area did {NAME} prefer?",
           "Was the seller of {T} willing to go lower?", "Do you remember if {NAME} wants to buy or rent?", "What did {NAME} say about {X}?",
           "Who was interested in {T} in {P}?", "Is {NAME} still interested?", "Did we agree on {X} with {NAME}?"],
    "ar": ["واش {NAME} قبل {X}؟", "هل أكد {NAME} الزيارة؟", "المالك تاع {P} موافق على {X}؟", "وقتاش كانت الزيارة مع {NAME}؟",
           "قداش حب يخلص {NAME}؟", "{NAME} واش من حومة كان يحب؟", "هل البائع في {P} مستعد ينقص في {X}؟",
           "تتفكر إذا {NAME} حاب يشري ولا يكري؟", "واش قال {NAME} على {X}؟", "شكون اللي كان مهتم ب{T} في {P}؟",
           "هل الزبون {NAME} مازال مهتم؟", "اتفقنا مع {NAME} على {X} ولا لا؟"],
}
# The same facts stated, to be saved: the contrast the model has to learn.
STATEMENT_REMEMBER = {
    "fr": ["Note que {NAME} a accepté {X}", "Retiens que le propriétaire à {P} est d'accord pour {X}", "Enregistre : {NAME} a confirmé la visite"],
    "en": ["Remember that {NAME} accepted {X}", "Note that the owner in {P} is okay with {X}", "Save this: {NAME} confirmed the visit"],
    "ar": ["سجل أن {NAME} قبل {X}", "تذكر أن المالك تاع {P} موافق على {X}", "احفظ: {NAME} أكد الزيارة"],
}
# Counterweights: the same question words asking about availability (a search) or about
# the world (out of scope), so "question" alone does not mean "recall".
QUESTION_SEARCH = {
    "ar": ["عندكم {T} فارغة في {P}؟", "واش تلقى لي {T} في {P}؟", "واش عندك {T} قريبة من {P}؟", "شكون عندو {T} للبيع في {P}؟",
           "وقتاش يكون عندكم {T} في {P}؟", "واش كاين {T} فيها {B} غرف؟"],
    "fr": ["Y a-t-il quelque chose comme {T} à louer à {P} ?", "Qui vend {T} à {P} en ce moment ?", "Quand aurez-vous {T} à {P} ?",
           "Est-ce qu'il reste {T} de {N} m² à {P} ?"],
    "en": ["Got any {T} for rent near {P}?", "Who is selling {T} in {P} right now?", "When will you have {T} in {P}?",
           "Is any {T} of {N} m² still available in {P}?"],
}
QUESTION_OUT_OF_SCOPE = {
    "ar": ["شكون ربح كأس العالم؟", "وقتاش يبدا رمضان هاد العام؟", "واش هي عاصمة كندا؟", "شكون كتب رواية اللص والكلاب؟",
           "واش راهو الجو في قسنطينة؟", "شحال عمر برج إيفل؟", "شكون أول واحد طلع للقمر؟"],
    "fr": ["Qui a gagné la coupe du monde ?", "Quand commence le ramadan cette année ?", "Quelle est la capitale du Canada ?",
           "Qui a écrit Les Misérables ?", "Quel temps fait-il à Constantine ?", "Qui a marché sur la Lune en premier ?"],
    "en": ["Who won the world cup?", "When does Ramadan start this year?", "What is the capital of Canada?",
           "Who wrote Hamlet?", "What's the weather like in Constantine?", "Who first walked on the Moon?"],
}
for intent, extra in (("property.search", QUESTION_SEARCH), ("out_of_scope", QUESTION_OUT_OF_SCOPE)):
    for lang, tpls in extra.items():
        EXTRA_TEMPLATES[intent].setdefault(lang, []).extend(tpls)
for intent, extra in (("memory.recall", QUESTION_RECALL), ("memory.remember", STATEMENT_REMEMBER)):
    for lang, tpls in extra.items():
        EXTRA_TEMPLATES[intent].setdefault(lang, []).extend(tpls)
for intent, by_lang in EXTRA_TEMPLATES.items():
    if intent in TEMPLATES:
        for lang, tpls in by_lang.items():
            TEMPLATES[intent].setdefault(lang, []).extend(tpls)


def gen_intents(rng, per_lang=90):
    out = []
    for intent, by_lang in TEMPLATES.items():
        for lang, tpls in by_lang.items():
            seen = set()
            for _ in range(per_lang * 4):
                if len(seen) >= per_lang:
                    break
                s = fill(rng, rng.choice(tpls), lang)
                if s not in seen:
                    seen.add(s)
                    out.append({"text": s, "intent": intent, "lang": lang, "source": "template", "synthetic": True})
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--training-data", required=True)
    ap.add_argument("--mlm-data", required=True, help="terraflow-mlm/data (for the locked benchmark and test set)")
    ap.add_argument("--out", default="training/data")
    ap.add_argument("--seed", type=int, default=7)
    args = ap.parse_args()
    rng = random.Random(args.seed)
    os.makedirs(args.out, exist_ok=True)
    dropped = collections.defaultdict(collections.Counter)

    recs = listings(args.training_data, dropped)
    props, client_requests = crm(args.training_data)

    # CRM property notes: real text, labels from the CRM columns.
    for p in props:
        recs.append({"id": p["id"], "group": f"crm-{p['id']}", "text": p["text"], "source": "crm_xlsx", "synthetic": False,
                     "labels": {"property_type": mapped(p["property_type"], PROPERTY_MAP, PROPERTY_DROP, dropped, "property_type"),
                                "status": mapped(p["status"], STATUS_MAP, STATUS_DROP, dropped, "status"),
                                "deed_type": None, "area_m2": None, "price_in_million": None}})

    # Leakage control: nothing that appears in the held-out sets may be trained on.
    held = []
    for name in ("locked_independent_benchmark_200.jsonl", "test.jsonl"):
        with open(os.path.join(args.mlm_data, name), encoding="utf-8") as f:
            held += [json.loads(l)["input_text"] for l in f if l.strip()]
    sys.path.insert(0, os.path.join(os.path.dirname(args.mlm_data), "src"))
    from terraflow_mlm.data import find_leaks

    leaks = set(find_leaks([r["text"] for r in recs], held))
    leaked_groups = {recs[i]["group"] for i in leaks}
    before = len(recs)
    recs = [r for r in recs if r["group"] not in leaked_groups]
    # exact duplicates across sources: keep the first
    seen, uniq = set(), []
    for r in recs:
        k = norm_key(r["text"])
        if k not in seen:
            seen.add(k)
            uniq.append(r)
    for r in uniq:
        r["lang"] = lang_of(r["text"])
    with open(os.path.join(args.out, "listings_new.jsonl"), "w", encoding="utf-8") as f:
        for r in uniq:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")

    # Intents: real listings + real client requests + templates in three languages.
    intents = [{"text": r["text"], "intent": "listing.analyze", "lang": r["lang"], "source": r["source"], "synthetic": r["synthetic"]}
               for r in uniq if r["lang"] in ("ar", "fr", "en", "mixed")]
    rng.shuffle(intents)
    intents = intents[:600]  # keep the classes roughly balanced
    intents += [{"text": t, "intent": "property.search", "lang": lang_of(t), "source": "crm_xlsx", "synthetic": False} for t in client_requests]
    intents += gen_intents(rng)
    with open(os.path.join(args.out, "intents.jsonl"), "w", encoding="utf-8") as f:
        for r in intents:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")

    report = {
        "listing_records_before_leak_filter": before,
        "removed_as_duplicates_of_held_out_sets": before - len(recs),
        "removed_groups": len(leaked_groups),
        "listing_records_written": len(uniq),
        "by_source": collections.Counter(r["source"] for r in uniq),
        "by_lang": collections.Counter(r["lang"] for r in uniq),
        "synthetic": sum(r["synthetic"] for r in uniq),
        "labels": {k: collections.Counter(r["labels"][k] for r in uniq) for k in ("property_type", "status", "deed_type")},
        "dropped_labels": {k: dict(v) for k, v in dropped.items()},
        "intents": collections.Counter(r["intent"] for r in intents),
        "intents_by_lang": collections.Counter(f"{r['intent']}:{r['lang']}" for r in intents),
        "crm_client_requests": len(client_requests),
    }
    with open(os.path.join(args.out, "report.json"), "w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=1, default=dict)
    print(json.dumps(report, ensure_ascii=False, indent=1, default=dict))


if __name__ == "__main__":
    main()
