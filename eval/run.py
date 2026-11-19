"""Aurioun evaluation harness: one command, every set, one result file.

    python eval/run.py --label baseline
    python eval/run.py --label e5-small --encoder text-encoder-e5 --suites retrieval

Starts its own Core (``serve`` on a free port) with a throw-away data directory, so
nothing is written to the real memory store; the language model, if one is installed,
is shared read-only from data/models. Writes eval/results/<label>.json and prints a
summary. Standard library only.

Suites
  retrieval   text.embed only (no intent head): Recall@1/5/10, MRR, nDCG@10 by query
              kind (same-language / cross-language) and language, plus ms per text
  intents     whole understanding layer on the training/intent_test*.jsonl sets
  routing     training/routing_test.jsonl: which capability the Core routes to
  quantities  one order message -> quantity (rules) and the language model's reading
  orders      whole order lists: quantity and status of every order
"""

import argparse
import collections
import json
import math
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SETS = os.path.join(ROOT, "eval", "sets")
INTENT_SETS = ["intent_test_handwritten.jsonl", "intent_test2_frozen.jsonl", "intent_test3_questions.jsonl"]
TYPE_TO_LABEL = {"calculate": "calculate", "remember": "memory.remember", "recall": "memory.recall", "capabilities": "help",
                 "greeting": "greeting", "search": "property.search", "delegate": "listing.analyze", "unknown": "out_of_scope",
                 "orders": "orders", "instruct": "instruct"}


def load(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(l) for l in f if l.strip()]


class Core:
    def __init__(self, exe, extra_config):
        self.tmp = tempfile.mkdtemp(prefix="aurioun-eval-")
        cfg = {"experts_dir": os.path.join(ROOT, "experts"), "data_dir": os.path.join(self.tmp, "data"),
               "language_model": {"models_dir": os.path.join(ROOT, "data", "models"), "catalog": os.path.join(ROOT, "config", "models.json"),
                                  "fallback": False}}
        for k, v in extra_config.items():
            cfg[k] = v
        self.cfg_path = os.path.join(self.tmp, "aurioun.json")
        with open(self.cfg_path, "w", encoding="utf-8") as f:
            json.dump(cfg, f)
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        self.port = s.getsockname()[1]
        s.close()
        self.base = f"http://127.0.0.1:{self.port}"
        self.proc = subprocess.Popen([exe, "--root", ROOT, "--config", self.cfg_path, "serve", "--port", str(self.port)],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                self.get("/v1/health")
                return
            except Exception:
                time.sleep(0.1)
        raise SystemExit("the Core did not start")

    def _req(self, method, path, body=None, timeout=300):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + path, data=data, method=method,
                                     headers={"Content-Type": "application/json", "Origin": self.base})
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.loads(r.read())

    def get(self, path):
        return self._req("GET", path)

    def post(self, path, body):
        return self._req("POST", path, body)

    def close(self):
        try:
            self.post("/v1/shutdown", {})
            self.proc.wait(timeout=10)
        except Exception:
            self.proc.kill()
        shutil.rmtree(self.tmp, ignore_errors=True)


# ---- retrieval ----------------------------------------------------------------------------

def embed(core, texts, component):
    out, ms = [], 0.0
    for i in range(0, len(texts), 32):
        body = {"capability": "text.embed", "input": {"texts": texts[i:i + 32]}}
        if component:
            body["component"] = component
        t0 = time.perf_counter()
        r = core.post("/v1/invoke", body)
        ms += (time.perf_counter() - t0) * 1000
        out.extend(r["output"]["embeddings"])
    return out, ms / max(len(texts), 1), r["component"] + "@" + r["version"]


def cos(a, b):
    return sum(x * y for x, y in zip(a, b)) / (math.sqrt(sum(x * x for x in a)) * math.sqrt(sum(y * y for y in b)) or 1.0)


def retrieval(core, args):
    corpus = load(os.path.join(SETS, "retrieval_corpus.jsonl"))
    queries = load(os.path.join(SETS, "retrieval_queries.jsonl"))
    dvec, ms_doc, comp = embed(core, [d["text"] for d in corpus], args.encoder)
    qvec, ms_q, _ = embed(core, [q["query"] for q in queries], args.encoder)
    rows = []
    for q, qv in zip(queries, qvec):
        ranked = sorted(range(len(corpus)), key=lambda i: -cos(qv, dvec[i]))
        ids = [corpus[i]["id"] for i in ranked]
        rel = set(q["relevant"])
        first = next((k for k, d in enumerate(ids) if d in rel), None)
        dcg = sum(1 / math.log2(k + 2) for k, d in enumerate(ids[:10]) if d in rel)
        idcg = sum(1 / math.log2(k + 2) for k in range(min(len(rel), 10)))
        rows.append({"id": q["id"], "lang": q["lang"], "kind": q["kind"], "top3": ids[:3], "relevant": q["relevant"],
                     "r1": float(first is not None and first < 1), "r5": len(rel & set(ids[:5])) / len(rel),
                     "r10": len(rel & set(ids[:10])) / len(rel), "rr": 0.0 if first is None else 1 / (first + 1), "ndcg10": dcg / idcg})

    def agg(rs):
        n = len(rs) or 1
        return {"n": len(rs), "recall@1": round(sum(r["r1"] for r in rs) / n, 3), "recall@5": round(sum(r["r5"] for r in rs) / n, 3),
                "recall@10": round(sum(r["r10"] for r in rs) / n, 3), "mrr": round(sum(r["rr"] for r in rs) / n, 3),
                "ndcg@10": round(sum(r["ndcg10"] for r in rs) / n, 3)}

    by = lambda key: {k: agg([r for r in rows if r[key] == k]) for k in sorted({r[key] for r in rows})}
    misses = [{"id": r["id"], "relevant": r["relevant"], "top3": r["top3"]} for r in rows if r["r1"] == 0]
    return {"component": comp, "all": agg(rows), "by_kind": by("kind"), "by_lang": by("lang"),
            "ms_per_text": {"documents": round(ms_doc, 2), "queries": round(ms_q, 2)}, "misses_at_1": misses}


# ---- understanding ------------------------------------------------------------------------

def intents(core, args):
    out = {}
    for name in INTENT_SETS:
        path = os.path.join(ROOT, "training", name)
        if not os.path.exists(path):
            continue
        rows = load(path)
        ok, by_lang, n_lang, errors = 0, collections.Counter(), collections.Counter(), []
        for r in rows:
            u = core.post("/v1/ask", {"text": r["text"]})["understanding"]
            it = u["intent"]
            # An Expert that takes the whole request is named by its capability.
            got = {"property.search": "property.search", "orders.allocate": "orders"}.get(it.get("capability"), it.get("capability")) if it["type"] == "handoff" else TYPE_TO_LABEL.get(it["type"], it["type"])
            good = got == r["intent"]
            ok += good
            n_lang[r["lang"]] += 1
            by_lang[r["lang"]] += good
            if not good:
                errors.append({"text": r["text"], "expected": r["intent"], "got": got, "source": u["source"]})
        out[name] = {"n": len(rows), "accuracy": round(ok / len(rows), 3),
                     "by_lang": {k: f"{by_lang[k]}/{n_lang[k]}" for k in sorted(n_lang)}, "errors": errors}
    return out


def routing(core, args):
    path = os.path.join(ROOT, "training", "routing_test.jsonl")
    if not os.path.exists(path):
        return {"skipped": "training/routing_test.jsonl not found"}
    rows = load(path)
    ok, errors = 0, []
    for r in rows:
        u = core.post("/v1/ask", {"text": r["text"]})["understanding"]
        caps = [x["capability"] for x in u["intent"].get("routes", [])]
        # The set's shorthand: "listing" = any listing.* capability, "none" = routed nowhere.
        if r["route"] == "none":
            good = not caps
        elif r["route"] == "listing":
            good = any(c.startswith("listing.") for c in caps)
        else:
            good = r["route"] in caps
        ok += good
        if not good:
            errors.append({"text": r["text"], "expected": r["route"], "got": caps or u["intent"]["type"]})
    return {"n": len(rows), "accuracy": round(ok / len(rows), 3), "errors": errors}


# ---- orders -------------------------------------------------------------------------------

def ask_orders(core, text):
    r = core.post("/v1/ask", {"text": text})
    if not isinstance(r.get("answer"), dict) or not isinstance(r["answer"].get("orders"), list):
        return None, r
    return r["answer"]["orders"], r


def quantities(core, args):
    rows = load(os.path.join(SETS, "quantities.jsonl"))
    res, by_lang, n_lang, model_ok, model_n = [], collections.Counter(), collections.Counter(), 0, 0
    for r in rows:
        # Order messages always arrive in lists, so each one is read as order 1 of a list;
        # the second order is a neutral filler.
        orders, raw = ask_orders(core, f"Order 1 — {r['text']}\nOrder 2 — merci")
        got = orders[0]["quantity"] if orders else None
        model = orders[0].get("model_quantity") if orders else None
        good = got == r["qty"]
        n_lang[r["lang"]] += 1
        by_lang[r["lang"]] += good
        if orders and "model_quantity" in orders[0]:
            model_n += 1
            model_ok += model == r["qty"]
        res.append({"id": r["id"], "text": r["text"], "expected": r["qty"], "rules": got, "read_from": orders[0]["quantity_read_from"] if orders else None,
                    "model": model, "ok": good, "tests": r["tests"]})
    n = len(rows)
    return {"n": n, "rules_accuracy": round(sum(x["ok"] for x in res) / n, 3),
            "by_lang": {k: f"{by_lang[k]}/{n_lang[k]}" for k in sorted(n_lang)},
            "model_accuracy": round(model_ok / model_n, 3) if model_n else None, "model_n": model_n,
            "errors": [x for x in res if not x["ok"]], "model_errors": [{"id": x["id"], "expected": x["expected"], "model": x["model"]} for x in res if model_n and x["model"] != x["expected"]]}


def order_lists(core, args):
    rows = load(os.path.join(SETS, "order_lists.jsonl"))
    res, orders_ok, orders_n, lists_ok = [], 0, 0, 0
    for r in rows:
        orders, raw = ask_orders(core, r["text"])
        got = [{"customer": o["customer"], "qty": o["quantity"], "status": o["status"]} for o in orders] if orders else None
        stock = raw.get("answer", {}).get("summary", {}).get("stock") if orders else None
        exact = got == r["expected"] and stock == r["stock"]
        lists_ok += exact
        per = []
        for i, e in enumerate(r["expected"]):
            g = got[i] if got and i < len(got) else None
            good = g is not None and g["qty"] == e["qty"] and g["status"] == e["status"]
            orders_ok += good
            orders_n += 1
            if not good:
                per.append({"order": i + 1, "expected": e, "got": g})
        res.append({"id": r["id"], "lang": r["lang"], "exact": exact, "stock": {"expected": r["stock"], "got": stock},
                    "understood_as": raw["understanding"]["intent"]["type"], "wrong_orders": per})
    return {"lists": len(rows), "lists_exact": lists_ok, "orders": orders_n, "orders_correct": orders_ok,
            "order_accuracy": round(orders_ok / orders_n, 3), "details": [x for x in res if not x["exact"]]}


SUITES = {"retrieval": retrieval, "intents": intents, "routing": routing, "quantities": quantities, "orders": order_lists}


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--label", required=True)
    ap.add_argument("--suites", default=",".join(SUITES))
    ap.add_argument("--encoder", help="component id that provides text.embed (default: the Core's choice)")
    ap.add_argument("--exe", default=os.path.join(ROOT, "target", "release", "aurioun.exe" if os.name == "nt" else "aurioun"))
    a = ap.parse_args()
    core = Core(a.exe, {})
    try:
        comps = core.get("/v1/components")
        comps = comps.get("components", comps) if isinstance(comps, dict) else comps
        report = {"label": a.label, "date": time.strftime("%Y-%m-%d %H:%M"), "hardware": core.get("/v1/hardware"),
                  "components": {c["id"]: c.get("active") for c in comps}, "suites": {}}
        for name in a.suites.split(","):
            t0 = time.perf_counter()
            report["suites"][name] = SUITES[name](core, a)
            report["suites"][name]["seconds"] = round(time.perf_counter() - t0, 1)
            print(f"{name}: done in {report['suites'][name]['seconds']} s", file=sys.stderr)
    finally:
        core.close()
    os.makedirs(os.path.join(ROOT, "eval", "results"), exist_ok=True)
    out = os.path.join(ROOT, "eval", "results", f"{a.label}.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=1)
    s = report["suites"]
    print(f"\n## {a.label}  ({out})")
    if "retrieval" in s:
        r = s["retrieval"]
        print(f"retrieval [{r['component']}]  all: {r['all']}")
        for k, v in r["by_kind"].items():
            print(f"  kind {k}: {v}")
        for k, v in r["by_lang"].items():
            print(f"  lang {k}: R@1 {v['recall@1']}  R@10 {v['recall@10']}  MRR {v['mrr']}  (n={v['n']})")
        print(f"  ms/text: {r['ms_per_text']}")
    if "intents" in s:
        for k, v in s["intents"].items():
            if isinstance(v, dict) and "accuracy" in v:
                print(f"intents {k}: {v['accuracy']} ({v['by_lang']})")
    if "routing" in s and "accuracy" in s["routing"]:
        print(f"routing: {s['routing']['accuracy']} (n={s['routing']['n']})")
    if "quantities" in s:
        q = s["quantities"]
        print(f"quantities: rules {q['rules_accuracy']} {q['by_lang']}; language model {q['model_accuracy']} (n={q['model_n']})")
    if "orders" in s:
        o = s["orders"]
        print(f"order lists: {o['lists_exact']}/{o['lists']} exact, orders {o['orders_correct']}/{o['orders']}")


if __name__ == "__main__":
    main()
