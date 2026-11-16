"""listing-classifier Expert: ACP v1 server (JSON lines on stdin/stdout).

Classifies Arabic / Darija / French real-estate listing text into property type,
status and deed type with an ONNX model. Heavy imports and the model are loaded
lazily, so `hello` and `health` stay cheap.
"""

import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
MODEL_DIR = os.path.join(HERE, "model")
sys.path.insert(0, os.path.join(HERE, "vendor"))  # terraflow_mlm.features, needed to unpickle the vectorizer

COMPONENT = "listing-classifier"
VERSION = "1.0.0"
CAPABILITY = "listing.classify"
MAX_BATCH = 256
PRECISION = os.environ.get("AURIOUN_PRECISION", "int8")

state = {"session": None, "vectorizer": None, "labels": None}


class AcpError(Exception):
    def __init__(self, code, message, retryable=False):
        super().__init__(message)
        self.code, self.retryable = code, retryable


def rss_mb():
    """Resident memory of this process in MB (no third-party dependency), or None."""
    try:
        if os.name == "nt":
            import ctypes
            from ctypes import wintypes

            class PMC(ctypes.Structure):
                _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
                    (n, ctypes.c_size_t)
                    for n in ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
                              "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage",
                              "PagefileUsage", "PeakPagefileUsage")
                ]

            k32 = ctypes.WinDLL("kernel32")
            k32.GetCurrentProcess.restype = wintypes.HANDLE
            psapi = ctypes.WinDLL("psapi")
            psapi.GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(PMC), wintypes.DWORD]
            pmc = PMC()
            pmc.cb = ctypes.sizeof(PMC)
            if psapi.GetProcessMemoryInfo(k32.GetCurrentProcess(), ctypes.byref(pmc), pmc.cb):
                return round(pmc.WorkingSetSize / 2**20, 1)
            return None
        with open("/proc/self/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    return round(int(line.split()[1]) / 1024, 1)
    except Exception:
        return None
    return None


def load():
    if state["session"] is not None:
        return 0.0
    t0 = time.perf_counter()
    model_file = {"int8": "model_int8.onnx", "fp32": "model.onnx"}.get(PRECISION)
    if model_file is None:
        raise AcpError("NOT_READY", f"unknown AURIOUN_PRECISION '{PRECISION}'")
    for name in (model_file, "vectorizer.joblib", "labels.json"):
        if not os.path.exists(os.path.join(MODEL_DIR, name)):
            raise AcpError("NOT_READY", f"missing model file: {name}")
    try:
        import joblib
        import onnxruntime as ort
    except ImportError as e:
        raise AcpError("NOT_READY", f"missing dependency: {e}") from e
    opts = ort.SessionOptions()
    opts.intra_op_num_threads = int(os.environ.get("AURIOUN_THREADS", "1"))
    opts.inter_op_num_threads = 1
    with open(os.path.join(MODEL_DIR, "labels.json"), encoding="utf-8") as f:
        state["labels"] = json.load(f)
    state["vectorizer"] = joblib.load(os.path.join(MODEL_DIR, "vectorizer.joblib"))
    state["session"] = ort.InferenceSession(
        os.path.join(MODEL_DIR, model_file), opts, providers=["CPUExecutionProvider"]
    )
    return round((time.perf_counter() - t0) * 1000, 1)


def unload():
    state.update(session=None, vectorizer=None, labels=None)
    import gc

    gc.collect()


def classify(inp):
    texts = inp.get("texts") if isinstance(inp, dict) else None
    if not isinstance(texts, list) or not all(isinstance(t, str) for t in texts):
        raise AcpError("INVALID_INPUT", 'expected {"texts": [string, ...]}')
    if len(texts) > MAX_BATCH:
        raise AcpError("INVALID_INPUT", f"batch too large ({len(texts)} > {MAX_BATCH})")
    load()
    if not texts:
        return {"predictions": []}
    import numpy as np

    tasks = state["labels"]["tasks"]
    threshold = float(state["labels"].get("abstain_threshold", 0.5))
    X = np.asarray(state["vectorizer"].transform(texts).toarray(), dtype=np.float32)
    outs = state["session"].run([f"{t}_probs" for t in tasks], {"features": X})
    preds = []
    for i, text in enumerate(texts):
        item = {}
        for (task, labels), probs in zip(tasks.items(), outs):
            k = int(probs[i].argmax())
            item[task] = {"label": labels[k], "confidence": round(float(probs[i][k]), 4)}
        item["abstain"] = bool(item["property_type"]["confidence"] < threshold or not text.strip())
        preds.append(item)
    return {"predictions": preds, "model_version": state["labels"].get("model_version")}


def handle(req):
    op = req.get("op")
    if op == "hello":
        return {"component": COMPONENT, "version": VERSION, "protocol": 1, "capabilities": [CAPABILITY]}
    if op == "health":
        loaded = state["session"] is not None
        return {"status": "ready" if loaded else "idle", "loaded": loaded, "rss_mb": rss_mb()}
    if op == "load":
        return {"loaded": True, "load_ms": load()}
    if op == "unload":
        unload()
        return {"loaded": False}
    if op == "invoke":
        if req.get("capability") != CAPABILITY:
            raise AcpError("UNKNOWN_CAPABILITY", f"unknown capability: {req.get('capability')}")
        return classify(req.get("input"))
    if op == "shutdown":
        return {}
    raise AcpError("BAD_REQUEST", f"unknown op: {op}")


def main():
    stdin = open(sys.stdin.fileno(), encoding="utf-8", newline="\n", closefd=False)
    stdout = open(sys.stdout.fileno(), "w", encoding="utf-8", newline="\n", closefd=False)
    for line in stdin:
        line = line.strip()
        if not line:
            continue
        rid, op = None, None
        try:
            req = json.loads(line)
            if not isinstance(req, dict):
                raise AcpError("BAD_REQUEST", "request must be a JSON object")
            rid, op = req.get("id"), req.get("op")
            resp = {"id": rid, "ok": True, "result": handle(req)}
        except json.JSONDecodeError as e:
            resp = {"id": None, "ok": False, "error": {"code": "BAD_REQUEST", "message": f"invalid JSON: {e}", "retryable": False}}
        except AcpError as e:
            resp = {"id": rid, "ok": False, "error": {"code": e.code, "message": str(e), "retryable": e.retryable}}
        except Exception as e:  # never die on a bad request; report it
            resp = {"id": rid, "ok": False, "error": {"code": "INTERNAL", "message": f"{type(e).__name__}: {e}", "retryable": True}}
        stdout.write(json.dumps(resp, ensure_ascii=False) + "\n")
        stdout.flush()
        if op == "shutdown":
            return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
