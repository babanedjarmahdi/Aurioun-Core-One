"""Score the installed text-encoder Expert (native binary, model only, no Core rules) on
intent test sets.

    python training/eval_intents_native.py [--version-dir experts/text-encoder/1.0.0] FILE.jsonl ...
"""

import argparse
import collections
import json
import os
import subprocess
import sys


def predict(version_dir, texts):
    exe = os.path.join(version_dir, "bin", "text-encoder.exe" if os.name == "nt" else "text-encoder")
    reqs = [{"id": i, "op": "invoke", "capability": "text.intent", "input": {"texts": texts[i:i + 64]}} for i in range(0, len(texts), 64)]
    stdin = "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in reqs) + '{"id":"end","op":"shutdown"}\n'
    out = subprocess.run([exe], input=stdin.encode("utf-8"), cwd=version_dir, capture_output=True, check=True).stdout.decode("utf-8")
    preds = []
    for line in out.splitlines():
        r = json.loads(line)
        if r["id"] != "end":
            assert r["ok"], r
            preds.extend(r["result"]["predictions"])
    return preds


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--version-dir", default="experts/text-encoder/1.0.0")
    ap.add_argument("files", nargs="+")
    a = ap.parse_args()
    report = {}
    for f in a.files:
        rows = [json.loads(l) for l in open(f, encoding="utf-8") if l.strip()]
        preds = predict(a.version_dir, [r["text"] for r in rows])
        by_lang, by_intent, errors = collections.Counter(), collections.Counter(), []
        tot_lang, tot_intent = collections.Counter(), collections.Counter()
        for r, p in zip(rows, preds):
            ok = p["intent"] == r["intent"]
            tot_lang[r["lang"]] += 1
            tot_intent[r["intent"]] += 1
            by_lang[r["lang"]] += ok
            by_intent[r["intent"]] += ok
            if not ok:
                errors.append(f'{r["intent"]:16} -> {p["intent"]:16} {p["confidence"]:.2f}  {r["text"]}')
        acc = sum(by_lang.values()) / len(rows)
        report[os.path.basename(f)] = {"n": len(rows), "accuracy": round(acc, 3),
                                       "by_lang": {k: round(by_lang[k] / v, 3) for k, v in tot_lang.items()},
                                       "by_intent": {k: f"{by_intent[k]}/{v}" for k, v in tot_intent.items()}}
        print(f"\n== {f}: {acc:.3f} ({len(rows)})", json.dumps(report[os.path.basename(f)]["by_lang"]))
        print("  ", json.dumps(report[os.path.basename(f)]["by_intent"], ensure_ascii=False))
        for e in errors:
            print("   ", e)
    return report


if __name__ == "__main__":
    main()
