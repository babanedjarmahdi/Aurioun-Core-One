"""Text normalisation and the sparse feature pipeline.

Features are text-only. The original pipeline appended (lat, lon) and silently
substituted the Ghardaia valley centre when coordinates were missing, which
baked a location prior into every prediction; that input has been removed.
"""

from __future__ import annotations

import re

import numpy as np
from scipy.sparse import csr_matrix
from sklearn.base import BaseEstimator, TransformerMixin
from sklearn.feature_extraction.text import TfidfVectorizer
from sklearn.pipeline import FeatureUnion

_DIACRITICS = re.compile(r"[ؐ-ًؚ-ٰٟۖ-ۭ]")
_TATWEEL = "ـ"
_DIGIT_MAP = str.maketrans("٠١٢٣٤٥٦٧٨٩۰۱۲۳۴۵۶۷۸۹", "01234567890123456789")
_LETTER_MAP = str.maketrans(
    {"أ": "ا", "إ": "ا", "آ": "ا", "ٱ": "ا", "ى": "ي", "ة": "ه", "ؤ": "و", "ئ": "ي"}
)
_WS = re.compile(r"\s+")


def normalize_text(text) -> str:
    """Lower-case, fold Arabic letter variants, map Arabic-Indic digits, drop diacritics."""
    t = "" if text is None else str(text)
    t = t.translate(_DIGIT_MAP).replace(_TATWEEL, "")
    t = _DIACRITICS.sub("", t)
    t = t.translate(_LETTER_MAP).lower()
    return _WS.sub(" ", t).strip()


# Patterns are written against *normalised* text (alef / ta-marbuta already folded).
LEXICAL_PATTERNS: tuple[tuple[str, str], ...] = (
    ("carcasse", r"كركاس|كاركاس|carcasse|بلاطفور|بلاط فورم|بوطو|مضالي|ضاله"),
    ("ferme", r"مزرع|فلاح|جنان|نخيل|اشجار|هكتار"),
    ("garage", r"كراج|غراج|garage|مستودع|هانغار|hangar|ديبو"),
    ("appartement", r"شقه|شقق|appartement|ابارتمو|ابرتمو|برطمه|\bf[1-6]\b|سيبر ?بوزي|duplex|دوبلكس"),
    ("commerce", r"محل|حوانيت|حانوت|دكان|local commercial"),
    ("villa", r"فيلا|villa|طابقين|r\+[1-4]"),
    ("maison", r"منزل|منازل|\bدار\b|حوش|سكن|حواش|غرف"),
    ("terrain", r"\bارض\b|قطعه ارض|بقعه|terrain|للمتر|صالحه للبناء"),
    ("location", r"للكراء|للايجار|ايجار|كراء|location|a louer|à louer"),
    ("echange", r"مبادله|تبادل|تبديل|echange|échange"),
    ("livret", r"دفتر عقاري|كدستر|كادستر|كارني|livret"),
    ("acte", r"مشهر|مسجل|توثيقي|موثق|بوتكي|بوتيكي|عقد رسمي|عقد ملكيه|acte"),
    ("sous_seing", r"عرفي"),
    ("possession", r"حيازه"),
    ("attribution", r"استفاده|اعانه"),
    ("timbre", r"تمبر|طابع|timbre"),
)


class LexicalPatternFeatures(BaseEstimator, TransformerMixin):
    """Binary keyword-presence indicators for domain idioms (Arabic, Darija, French)."""

    def __init__(self, weight: float = 1.0):
        self.weight = weight

    def fit(self, X, y=None):
        return self

    def transform(self, X):
        pats = [re.compile(p) for _, p in LEXICAL_PATTERNS]
        X = list(X)
        rows = np.zeros((len(X), len(pats)), dtype=np.float32)
        for i, text in enumerate(X):
            t = normalize_text(text)
            for j, p in enumerate(pats):
                if p.search(t):
                    rows[i, j] = self.weight
        return csr_matrix(rows)

    def get_feature_names_out(self, input_features=None):
        return np.array([name for name, _ in LEXICAL_PATTERNS], dtype=object)


def build_feature_union(char_max_features: int = 3000, word_max_features: int = 1500) -> FeatureUnion:
    """Character n-grams + word n-grams + lexical indicators, all on normalised text."""
    return FeatureUnion(
        [
            (
                "char",
                TfidfVectorizer(
                    preprocessor=normalize_text,
                    analyzer="char_wb",
                    ngram_range=(2, 5),
                    min_df=2,
                    max_features=char_max_features,
                    sublinear_tf=True,
                    dtype=np.float32,
                ),
            ),
            (
                "word",
                TfidfVectorizer(
                    preprocessor=normalize_text,
                    analyzer="word",
                    token_pattern=r"(?u)\b[^\W\d_]\w*\b",
                    ngram_range=(1, 2),
                    min_df=2,
                    max_features=word_max_features,
                    sublinear_tf=True,
                    dtype=np.float32,
                ),
            ),
            ("lex", LexicalPatternFeatures()),
        ]
    )


def featurize(vectorizer, texts) -> np.ndarray:
    """Dense float32 feature matrix for a list of raw texts."""
    return np.asarray(vectorizer.transform(list(texts)).toarray(), dtype=np.float32)
