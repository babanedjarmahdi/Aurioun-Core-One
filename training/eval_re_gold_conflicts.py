"""Measure reconciliation conflicts through the Core on RE-Gold.

    python training/eval_re_gold_conflicts.py --label before
    python training/eval_re_gold_conflicts.py --label after --set holdout

Starts its own Core (``serve`` on a free port) with a throw-away data directory, sends
every RE-Gold text to ``/v1/ask`` with the installed Experts, and counts:

  * the overall Core status (ok / partial / conflict / uncertain / abstained / error),
  * per-field conflicts and accuracy-resolved fields from ``reconciliation``,
  * how often the ``status`` field is the one in conflict,
  * whether ``listing-classifier`` was actually invoked.

The same records before and after a manifest change show what the change did. Writes
``eval/results/re-gold-conflicts-<set>[-<label>].json``. Exit code 0 always; the report is
the result.
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import eval_re_gold as gold  # noqa: E402


class Core:
    def __init__(self, exe: str):
        self.tmp = tempfile.mkdtemp(prefix="aurioun-conflicts-")
        cfg = {
            "experts_dir": os.path.join(ROOT, "experts"),
            "data_dir": os.path.join(self.tmp, "data"),
            "language_model": {
                "models_dir": os.path.join(ROOT, "data", "models"),
                "catalog": os.path.join(ROOT, "config", "models.json"),
                "fallback": False,
            },
        }
        self.cfg_path = os.path.join(self.tmp, "aurioun.json")
        with open(self.cfg_path, "w", encoding="utf-8") as f:
            json.dump(cfg, f)
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        self.port = s.getsockname()[1]
        s.close()
        self.base = f"http://127.0.0.1:{self.port}"
        self.proc = subprocess.Popen(
            [exe, "--root", ROOT, "--config", self.cfg_path, "serve", "--port", str(self.port)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(200):
            try:
                self.get("/v1/health")
                return
            except Exception:
                time.sleep(0.1)
        raise SystemExit("the Core did not start")

    def _req(self, method, path, body=None, timeout=300):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(
            self.base + path,
            data=data,
            method=method,
            headers={"Content-Type": "application/json", "Origin": self.base},
        )
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.loads(r.read())

    def get(self, path):
        return self._req("GET", path)

    def post(self, path, body):
        return self._req("POST", path, body)

    def close(self):
        try:
            self.post("/v1/shutdown", {})
            self.proc.wait(timeout=15)
        except Exception:
            self.proc.kill()
        shutil.rmtree(self.tmp, ignore_errors=True)


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", default=os.path.join(ROOT, "target", "release", "aurioun.exe" if os.name == "nt" else "aurioun"))
    ap.add_argument("--data", default=os.path.join(ROOT, "training", "data", "re-gold"))
    ap.add_argument("--set", default="gold", choices=["gold", "holdout"])
    ap.add_argument("--label", default="")
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--out", default="")
    a = ap.parse_args()

    rows = gold.load(a.data, "holdout_" if a.set == "holdout" else "")
    if a.limit:
        rows = rows[: a.limit]

    core = Core(a.exe)
    statuses = collections.Counter()
    conflicts = collections.Counter()
    resolved = collections.Counter()
    field_status = collections.Counter()
    fallback_fields = collections.Counter()
    status_conflicts = status_resolved = classifier_ran = 0
    errors, records = [], []
    t0 = time.time()
    try:
        for i, r in enumerate(rows, 1):
            try:
                resp = core.post("/v1/ask", {"text": r["text"]})
            except Exception as e:  # noqa: BLE001 - the report carries the failure
                errors.append({"id": r.get("id"), "error": str(e)})
                continue
            statuses[resp.get("status")] += 1
            rec = resp.get("reconciliation") or {}
            cs = rec.get("conflicts") or []
            rs = rec.get("resolved") or []
            conflicts.update(cs)
            resolved.update(rs)
            for rep in (rec.get("fields") or {}).values():
                st = rep.get("status")
                if st:
                    field_status[st] += 1
            for f, rep in (rec.get("fields") or {}).items():
                if rep.get("status") == "fallback":
                    fallback_fields[f] += 1
            status_conflicts += "status" in cs
            status_resolved += "status" in rs
            if any(s.get("component") == "listing-classifier" for s in resp.get("steps") or []):
                classifier_ran += 1
            records.append({"id": r.get("id"), "status": resp.get("status"), "conflicts": cs, "resolved": rs})
            if i % 25 == 0:
                print(f"  {i}/{len(rows)}", file=sys.stderr, flush=True)
    finally:
        core.close()

    report = {
        "set": a.set,
        "label": a.label,
        "n": len(rows),
        "seconds": round(time.time() - t0, 1),
        "core_status": dict(statuses),
        "conflict_fields": dict(conflicts),
        "resolved_fields": dict(resolved),
        "field_report_status": dict(field_status),
        "fallback_fields": dict(fallback_fields),
        "status_field_conflicts": status_conflicts,
        "status_field_resolved": status_resolved,
        "listing_classifier_ran": classifier_ran,
        "errors": errors,
        "records": records,
    }
    out = a.out or os.path.join(
        ROOT, "eval", "results", f"re-gold-conflicts-{a.set}{'-' + a.label if a.label else ''}.json"
    )
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=1)
    summary = {
        k: report[k]
        for k in (
            "set", "label", "n", "core_status", "conflict_fields", "resolved_fields",
            "field_report_status", "status_field_conflicts", "status_field_resolved",
            "listing_classifier_ran", "seconds",
        )
    }
    print(json.dumps(summary, ensure_ascii=False, indent=1))
    print(out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
