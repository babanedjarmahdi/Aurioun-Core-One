"""Score the real-estate LoRA through llama.cpp — the same path production uses.

Transformers generation on granite-3.1-1b-a400m runs at ~2 tok/s on this machine, so scoring a
validation set through `train_lora.py` is not practical; llama.cpp answers the same prompt in a
fraction of the time. This script starts `llama-server` with the base GGUF and an optional
LoRA adapter, sends every validation example, and reports per-field accuracy.

    python training/eval_listing_lora.py --limit 80
    python training/eval_listing_lora.py --lora "" --limit 40      # the base model
    python training/eval_listing_lora.py --lora models-src/terraflow-agency-v3-granite-1b-a400m.gguf

Exits 0 always; the numbers are the result.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import socket
import subprocess
import sys
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_SERVER = os.path.join(ROOT, "data", "models", "runtime", "llama.cpp-b12521", "llama-server.exe")
DEFAULT_MODEL = os.path.join(ROOT, "data", "models", "granite-3.1-1b-a400m",
                             "granite-3.1-1b-a400m-instruct-Q4_K_M.gguf")
DEFAULT_DATA = os.path.join(ROOT, "training", "data", "agency-lora", "val.jsonl")

FIELDS = ["property_type", "status", "deed_type", "area_m2", "price_in_million", "price_per_meter",
          "location", "phone", "deal", "area_parts", "price_bargain", "price_estimated", "utilities"]


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def wait_healthy(port: int, timeout: float = 120.0) -> bool:
    t0 = time.time()
    while time.time() - t0 < timeout:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2) as r:
                if r.status == 200:
                    return True
        except Exception:
            time.sleep(1.0)
    return False


def chat(port: int, messages: list[dict], max_tokens: int = 460) -> str:
    body = json.dumps({"messages": messages, "max_tokens": max_tokens, "temperature": 0,
                       "stream": False}, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/chat/completions", data=body,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=300) as r:
        j = json.loads(r.read().decode("utf-8"))
    return j["choices"][0]["message"]["content"]


def same(a, b) -> bool:
    if isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool):
        return abs(a - b) <= 0.005 * max(abs(a), abs(b), 1)
    return json.dumps(a, sort_keys=True, ensure_ascii=False) == json.dumps(b, sort_keys=True, ensure_ascii=False)


def parse(text: str):
    try:
        return json.loads(text[text.index("{"): text.rindex("}") + 1])
    except Exception:
        return None


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--server", default=DEFAULT_SERVER)
    ap.add_argument("--model", default=DEFAULT_MODEL)
    ap.add_argument("--lora", default=os.path.join(ROOT, "models-src", "terraflow-agency-v3-granite-1b-a400m.gguf"),
                    help='adapter GGUF; pass "" for the base model')
    ap.add_argument("--data", default=DEFAULT_DATA)
    ap.add_argument("--limit", type=int, default=80)
    ap.add_argument("--threads", type=int, default=6)
    ap.add_argument("--out", default="")
    a = ap.parse_args()

    rows = [json.loads(l) for l in open(a.data, encoding="utf-8") if l.strip()][: a.limit or None]
    port = free_port()
    cmd = [a.server, "-m", a.model, "--host", "127.0.0.1", "--port", str(port),
           "-c", "4096", "-t", str(a.threads), "-np", "1", "--jinja", "--no-webui", "--no-repack"]
    if a.lora:
        cmd += ["--lora", a.lora]
    print("starting:", " ".join(cmd))
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        if not wait_healthy(port):
            print("server did not become healthy", file=sys.stderr)
            return 1
        per = {f: [0, 0] for f in FIELDS}
        parsed_n = 0
        samples = []
        t0 = time.time()
        for i, ex in enumerate(rows, 1):
            text = chat(port, ex["messages"][:-1])
            gold = json.loads(ex["messages"][-1]["content"])
            got = parse(text)
            if got is None:
                if len(samples) < 5:
                    samples.append({"unparsable": text[:160]})
                continue
            parsed_n += 1
            for f in FIELDS:
                per[f][1] += 1
                per[f][0] += same(got.get(f), gold.get(f))
            if i % 10 == 0:
                print(f"  {i}/{len(rows)}  ({time.time() - t0:.0f}s)", flush=True)
        res = {
            "lora": os.path.basename(a.lora) if a.lora else None,
            "n": len(rows),
            "json_parse_rate": round(parsed_n / max(len(rows), 1), 3),
            "per_field": {f: round(c / max(n, 1), 3) for f, (c, n) in per.items()},
            "mean_field_accuracy": round(sum(c for c, _ in per.values()) / max(sum(n for _, n in per.values()), 1), 3),
            "seconds": round(time.time() - t0, 1),
            "samples": samples,
        }
        print(json.dumps(res, ensure_ascii=False, indent=1))
        if a.out:
            json.dump(res, open(a.out, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
        return 0
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except Exception:
            proc.kill()


if __name__ == "__main__":
    raise SystemExit(main())
