"""Profile where the Python listing-classifier spends memory and load time.

    python tools/profile/profile_classifier.py experts/listing-classifier/1.0.0

Runs each load step in order inside one fresh process and records, after each step,
wall time, working set and committed (private) memory. Standard library + the Expert's
own dependencies only.
"""

import ctypes
import json
import os
import sys
import time


def mem():
    if os.name != "nt":
        with open("/proc/self/status") as f:
            d = dict(l.split(":", 1) for l in f if ":" in l)
        return float(d["VmRSS"].split()[0]) / 1024, None

    class PMC(ctypes.Structure):
        _fields_ = [("cb", ctypes.c_ulong), ("PageFaultCount", ctypes.c_ulong)] + [
            (n, ctypes.c_size_t)
            for n in ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage",
                      "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage",
                      "PrivateUsage")
        ]

    k32 = ctypes.WinDLL("kernel32")
    k32.GetCurrentProcess.restype = ctypes.c_void_p
    psapi = ctypes.WinDLL("psapi")
    psapi.GetProcessMemoryInfo.argtypes = [ctypes.c_void_p, ctypes.POINTER(PMC), ctypes.c_ulong]
    c = PMC()
    c.cb = ctypes.sizeof(PMC)
    psapi.GetProcessMemoryInfo(k32.GetCurrentProcess(), ctypes.byref(c), c.cb)
    return c.WorkingSetSize / 2**20, c.PrivateUsage / 2**20


def main():
    here = os.path.abspath(sys.argv[1])
    model = os.path.join(here, "model")
    sys.path.insert(0, os.path.join(here, "vendor"))
    rows = []
    t_start = time.perf_counter()
    last = [t_start]

    def step(name):
        now = time.perf_counter()
        ws, priv = mem()
        rows.append({"step": name, "ms": round((now - last[0]) * 1000, 1), "working_set_mb": round(ws, 1),
                     "private_mb": None if priv is None else round(priv, 1)})
        last[0] = now

    step("interpreter start")
    import numpy as np  # noqa: F401

    step("import numpy")
    import scipy.sparse  # noqa: F401

    step("import scipy.sparse")
    import sklearn.feature_extraction.text  # noqa: F401
    import sklearn.pipeline  # noqa: F401

    step("import sklearn (TfidfVectorizer, FeatureUnion)")
    import onnxruntime as ort

    step("import onnxruntime")
    import joblib

    step("import joblib")
    vec = joblib.load(os.path.join(model, "vectorizer.joblib"))
    step("unpickle vectorizer (vocabularies)")
    for prec, fname in (("int8", "model_int8.onnx"), ("fp32", "model.onnx")):
        opts = ort.SessionOptions()
        opts.intra_op_num_threads = 1
        sess = ort.InferenceSession(os.path.join(model, fname), opts, providers=["CPUExecutionProvider"])
        step(f"ONNX session {prec} ({os.path.getsize(os.path.join(model, fname)) / 2**20:.1f} MB file)")
        X = vec.transform(["فيلا للبيع 300م عقد موثق"]).toarray().astype("float32")
        sess.run(None, {"features": X})
        step(f"first inference {prec}")
        del sess
    t_feat = time.perf_counter()
    for _ in range(200):
        vec.transform(["شقة F4 للكراء بوسط المدينة 120م² هاتف 0770123456 عقد موثق مسجل"]).toarray()
    feat_ms = (time.perf_counter() - t_feat) * 1000 / 200
    print(json.dumps({"python": sys.version.split()[0], "steps": rows,
                      "featurise_one_text_ms": round(feat_ms, 3),
                      "vocabulary_sizes": {n: len(t.vocabulary_) for n, t in vec.transformer_list if hasattr(t, "vocabulary_")},
                      "total_ms": round((time.perf_counter() - t_start) * 1000, 1)}, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
