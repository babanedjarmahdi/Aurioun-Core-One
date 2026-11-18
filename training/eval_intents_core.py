"""Score the whole Core (rules + intent model + question rule) on intent test sets through
a running management API. Requests that save notes do save them, so point the Core at a
throw-away data directory.

    python training/eval_intents_core.py --base http://127.0.0.1:7399 FILE.jsonl ...
"""

import argparse
import collections
import json
import sys
import urllib.request

# Core intent type -> test-set label
TYPE_TO_LABEL = {"calculate": "calculate", "remember": "memory.remember", "recall": "memory.recall", "capabilities": "help",
                 "greeting": "greeting", "search": "property.search", "delegate": "listing.analyze", "unknown": "out_of_scope"}


def ask(base, text):
    req = urllib.request.Request(base + "/v1/ask", data=json.dumps({"text": text}).encode(), headers={"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read())


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:7399")
    ap.add_argument("files", nargs="+")
    a = ap.parse_args()
    for f in a.files:
        rows = [json.loads(l) for l in open(f, encoding="utf-8") if l.strip()]
        ok, by_lang, tot_lang, by_source = 0, collections.Counter(), collections.Counter(), collections.Counter()
        errors = []
        for r in rows:
            u = ask(a.base, r["text"])["understanding"]
            got = TYPE_TO_LABEL.get(u["intent"]["type"], u["intent"]["type"])
            good = got == r["intent"]
            ok += good
            tot_lang[r["lang"]] += 1
            by_lang[r["lang"]] += good
            by_source[u.get("source")] += 1
            if not good:
                errors.append(f'{r["intent"]:16} -> {got:16} [{u.get("source")}]  {r["text"]}')
        print(f"\n== {f}: {ok}/{len(rows)} = {ok / len(rows):.3f}", {k: round(by_lang[k] / v, 3) for k, v in tot_lang.items()}, dict(by_source))
        for e in errors:
            print("   ", e)


if __name__ == "__main__":
    main()
