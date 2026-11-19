"""Routing by meaning: does each request reach the right capability? Runs against a
running Core (management API).

    python training/eval_routing.py --base http://127.0.0.1:7399 [training/routing_test.jsonl]

Expected route per line: a capability name ("units.convert"), "listing" (any listing.*
capability) or "none" (the Core abstains).
"""

import argparse
import json
import sys
import urllib.request


def ask(base, text):
    req = urllib.request.Request(base + "/v1/ask", data=json.dumps({"text": text}).encode(), headers={"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.loads(r.read())


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:7399")
    ap.add_argument("file", nargs="?", default="training/routing_test.jsonl")
    a = ap.parse_args()
    rows = [json.loads(l) for l in open(a.file, encoding="utf-8") if l.strip()]
    ok = 0
    for row in rows:
        r = ask(a.base, row["text"])
        u = r["understanding"]
        caps = sorted({rt["capability"] for rt in u["intent"].get("routes", [])}) if u["intent"]["type"] == "delegate" else []
        if row["route"] == "none":
            good = u["intent"]["type"] == "unknown"
        elif row["route"] == "listing":
            good = bool(caps) and all(c.startswith("listing.") for c in caps)
        else:
            good = caps == [row["route"]]
        ok += good
        top = " ".join(f'{m["capability"]}:{m["score"]:.2f}' for m in (u.get("meaning") or []))
        ans = r.get("answer")
        ans = ans.get("answer") if isinstance(ans, dict) and "answer" in ans else ""
        print(f'{"OK " if good else "XX "} want {row["route"]:14} got {u["intent"]["type"]:9} {",".join(caps):34} [{u["source"]}] {top:60} {ans}  <- {row["text"][:50]}')
    print(f"\nrouting correct: {ok}/{len(rows)}")


if __name__ == "__main__":
    main()
