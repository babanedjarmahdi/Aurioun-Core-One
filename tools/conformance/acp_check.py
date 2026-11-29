"""ACP v1 conformance checker and micro-benchmark for one component version directory.

    python tools/conformance/acp_check.py experts/listing-rules/1.0.0 --node node
    python tools/conformance/acp_check.py experts/listing-classifier/1.0.0 --python .venv/Scripts/python.exe

Standard library only, so it runs on any target machine. It starts the component exactly
as the Core would, checks every protocol rule it can observe, measures real timings and
resident memory, and writes a JSON report. Nothing is estimated: a number that cannot be
measured is reported as null.
"""

import argparse
import ctypes
import json
import os
import platform
import statistics
import subprocess
import sys
import threading
import time

REQUIRED = ["id", "version", "kind", "protocol", "entrypoint", "capabilities", "dependencies",
            "runtime", "hardware", "memory", "execution_modes", "compatibility", "health", "errors"]
SAMPLE_TEXTS = [
    "فيلا فخمة للبيع في حي البهجة 240 متر مربع دفتر عقاري طالب 3 مليار هاتف 0550112233",
    "قطعة أرض صالحة للبناء مساحتها 300م عقد موثق",
    "شقة F4 للكراء بوسط المدينة 120م² هاتف 0770123456",
    "محل تجاري للبيع مساحة 45م بواجهة على الشارع الرئيسي",
    "كركاس طابقين في التوزوز 160متر شهادة حيازة",
    "Appartement F3 à louer centre ville 80m2",
    "مزرعة نخيل 2 هكتار مع بئر للمبادلة",
    "منزل حوش 4 غرف 130م عقد مسجل طالب 650 مليون",
]


def rss_mb(pid):
    """Resident set size of a process in MB, or None if it cannot be read."""
    try:
        if os.name == "nt":
            class PMC(ctypes.Structure):
                _fields_ = [("cb", ctypes.c_ulong), ("PageFaultCount", ctypes.c_ulong),
                            ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                            ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]
            k32 = ctypes.WinDLL("kernel32", use_last_error=True)
            psapi = ctypes.WinDLL("psapi", use_last_error=True)
            k32.OpenProcess.restype = ctypes.c_void_p
            h = k32.OpenProcess(0x1000 | 0x0010, False, pid)  # QUERY_LIMITED_INFORMATION | VM_READ
            if not h:
                return None
            pmc = PMC()
            pmc.cb = ctypes.sizeof(PMC)
            ok = psapi.GetProcessMemoryInfo(ctypes.c_void_p(h), ctypes.byref(pmc), pmc.cb)
            k32.CloseHandle(ctypes.c_void_p(h))
            return round(pmc.WorkingSetSize / 2**20, 1) if ok else None
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    return round(int(line.split()[1]) / 1024, 1)
    except Exception:
        return None
    return None


class Component:
    def __init__(self, directory, manifest, runtimes):
        ep = manifest["entrypoint"]
        cmd = ep["command"]
        for name, path in runtimes.items():
            if name == "__env__":
                continue
            cmd = cmd.replace("${" + name + "}", path)
        cmd = cmd.replace("${dir}", directory)
        if "${" in cmd:
            raise SystemExit(f"no runtime given for {ep['command']} (pass --python / --node)")
        # Same rule as the Core: a command with a path separator is relative to the
        # component directory; on Windows ".exe" may be omitted.
        if ("/" in cmd or "\\" in cmd) and not os.path.isabs(cmd):
            cmd = os.path.join(directory, cmd)
        if os.name == "nt" and ("/" in cmd or "\\" in cmd) and not os.path.exists(cmd) and os.path.exists(cmd + ".exe"):
            cmd += ".exe"
        env = {**os.environ, **ep.get("env", {}), "PYTHONUTF8": "1", **runtimes.get("__env__", {})}
        env.setdefault("AURIOUN_PERMISSIONS", json.dumps({"approval": "required"}))
        self.t_spawn = time.perf_counter()
        self.proc = subprocess.Popen([cmd, *ep["args"]], cwd=directory, env=env, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.next_id = 0

    def call(self, op, timeout=60.0, raw=None, **fields):
        self.next_id += 1
        line = raw if raw is not None else json.dumps({"id": self.next_id, "op": op, **fields}, ensure_ascii=False)
        box = {}

        def reader():
            box["line"] = self.proc.stdout.readline()

        t0 = time.perf_counter()
        self.proc.stdin.write((line + "\n").encode("utf-8"))
        self.proc.stdin.flush()
        th = threading.Thread(target=reader, daemon=True)
        th.start()
        th.join(timeout)
        ms = (time.perf_counter() - t0) * 1000
        if th.is_alive():
            self.proc.kill()
            raise TimeoutError(f"{op}: no response within {timeout}s")
        if not box.get("line"):
            raise RuntimeError(f"{op}: component closed stdout (exit code {self.proc.poll()})")
        return json.loads(box["line"].decode("utf-8")), ms


def component_rss(comp):
    """Memory as reported by the component itself; fall back to the OS view of the child pid."""
    try:
        r, _ = comp.call("health")
        own = (r.get("result") or {}).get("rss_mb")
        if own is not None:
            return own
    except Exception:
        pass
    return rss_mb(comp.proc.pid)


def pct(values, p):
    values = sorted(values)
    return round(values[min(len(values) - 1, int(round(p / 100 * (len(values) - 1))))], 3)


def default_sample_for(manifest):
    cid = manifest.get("id", "")
    samples = {
        "commerce": ("orders.allocate", {"text": "5 x widget A, 3 x widget B"}),
        "reason": ("reason.compare", {"a": {"price": 100}, "b": {"price": 120}}),
        "fs": ("fs.watches", {}),
        "web": ("url.watches", {}),
        "db": ("db.watches", {}),
        "exec": ("system.info", {}),
        "desktop": ("system.status", {}),
        "telegram-pc": ("telegram.check", {}),
        "llm-local": ("text.generate", {"prompt": "hi", "max_tokens": 2, "temperature": 0}),
    }
    return samples.get(cid)


def bad_input_for(cap_spec):
    schema = cap_spec.get("input_schema") or {}
    props = schema.get("properties") or {}
    req = schema.get("required") or []
    if req:
        first = req[0]
        ftype = (props.get(first) or {}).get("type")
        wrong = 123456 if ftype in ("string", "array", "boolean") else "not-valid-object"
        return {first: wrong}
    if "texts" in props:
        return {"texts": "not a list"}
    return {"_unexpected_invalid_probe": [1, 2, 3]}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("directory")
    ap.add_argument("--python", default=sys.executable)
    ap.add_argument("--node", default="node")
    ap.add_argument("--iterations", type=int, default=200)
    ap.add_argument("--out", default=None)
    ap.add_argument("--input", default=None, help="JSON object override for non-texts sample invoke")
    ap.add_argument("--env", action="append", default=[], help="KEY=VALUE override for the component (repeatable)")
    args = ap.parse_args()

    directory = os.path.abspath(args.directory)
    with open(os.path.join(directory, "component.json"), encoding="utf-8") as f:
        manifest = json.load(f)
    checks, bench = [], {}

    def check(name, ok, detail=""):
        checks.append({"check": name, "pass": bool(ok), "detail": str(detail)[:200]})

    missing = [k for k in REQUIRED if k not in manifest]
    check("manifest has every required field", not missing, missing)
    check("manifest protocol is 1", manifest.get("protocol") == 1)
    caps = [c["name"] for c in manifest.get("capabilities", [])]
    check("manifest declares capabilities with schemas",
          caps and all("input_schema" in c and "output_schema" in c for c in manifest["capabilities"]))

    comp = Component(directory, manifest, {"python": args.python, "node": args.node,
                                           "__env__": dict(kv.split("=", 1) for kv in args.env)})
    try:
        r, _ = comp.call("hello", protocol=1, timeout=manifest["health"]["startup_timeout_ms"] / 1000)
        bench["startup_to_hello_ms"] = round((time.perf_counter() - comp.t_spawn) * 1000, 1)
        check("hello succeeds", r.get("ok"), r)
        res = r.get("result", {})
        check("hello identity matches manifest", res.get("component") == manifest["id"] and res.get("version") == manifest["version"], res)
        check("hello capabilities match manifest", sorted(res.get("capabilities", [])) == sorted(caps), res)

        r, _ = comp.call("health")
        check("component is not loaded after hello (lazy loading)", r.get("ok") and r["result"].get("loaded") is False, r)
        time.sleep(0.3)
        bench["rss_idle_mb"] = component_rss(comp)

        r, _ = comp.call("nonsense-op")
        check("unknown op -> BAD_REQUEST", r.get("ok") is False and r["error"]["code"] == "BAD_REQUEST", r)
        r, _ = comp.call(None, raw="{this is not json")
        check("malformed JSON -> BAD_REQUEST, process survives", r.get("ok") is False and r["error"]["code"] == "BAD_REQUEST", r)
        r, _ = comp.call("invoke", capability="no.such.capability", input={})
        check("unknown capability -> UNKNOWN_CAPABILITY", r.get("ok") is False and r["error"]["code"] == "UNKNOWN_CAPABILITY", r)
        r, _ = comp.call("health")
        check("errors did not load the model", r.get("ok") and r["result"].get("loaded") is False, r)

        first_cap = manifest["capabilities"][0]
        is_texts = "texts" in (first_cap.get("input_schema", {}).get("properties") or {})
        r, _ = comp.call("invoke", capability=caps[0], input=bad_input_for(first_cap))
        if first_cap.get("input_schema", {}).get("required") or is_texts:
            expected_codes = ("INVALID_INPUT", "NOT_READY") if manifest.get("permissions") else ("INVALID_INPUT",)
            check("bad input -> INVALID_INPUT", r.get("ok") is False and (r.get("error") or {}).get("code") in expected_codes, r)
        else:
            check("bad/probe input does not crash component", "ok" in r, r)

        r, ms = comp.call("load", timeout=120)
        if manifest.get("permissions"):
            check("load succeeds (or NOT_READY without grant)",
                  (r.get("ok") and r["result"].get("loaded") is True) or (r.get("error") or {}).get("code") == "NOT_READY", r)
        else:
            check("load succeeds", r.get("ok") and r["result"].get("loaded") is True, r)
        bench["load_ms"] = round(ms, 1)

        if is_texts:
            r, ms = comp.call("invoke", capability=caps[0], input={"texts": SAMPLE_TEXTS})
            check("invoke succeeds", r.get("ok"), r.get("error"))
            out_key = first_cap["output_schema"]["required"][0]
            rows = (r.get("result") or {}).get(out_key)
            check("one output row per input, in order", isinstance(rows, list) and len(rows) == len(SAMPLE_TEXTS))
            bench["first_invoke_batch8_ms"] = round(ms, 2)
            bench["sample_output"] = rows[:2] if isinstance(rows, list) else None
            r, _ = comp.call("invoke", capability=caps[0], input={"texts": []})
            check("empty batch -> empty result", r.get("ok") and r["result"].get(out_key) == [], r)

            for label, batch in (("batch1", SAMPLE_TEXTS[:1]), ("batch8", SAMPLE_TEXTS), ("batch32", SAMPLE_TEXTS * 4)):
                for _ in range(10):
                    comp.call("invoke", capability=caps[0], input={"texts": batch})
                lat = [comp.call("invoke", capability=caps[0], input={"texts": batch})[1] for _ in range(args.iterations)]
                bench[label] = {
                    "iterations": len(lat), "p50_ms": pct(lat, 50), "p95_ms": pct(lat, 95), "p99_ms": pct(lat, 99),
                    "mean_ms": round(statistics.fmean(lat), 3),
                    "texts_per_s": round(len(batch) * 1000 / statistics.fmean(lat), 1),
                }
            reload_cap, reload_in = caps[0], {"texts": SAMPLE_TEXTS[:1]}
        else:
            sample = (caps[0], json.loads(args.input)) if args.input else default_sample_for(manifest)
            if sample is not None:
                scap, sin = sample
                r, ms = comp.call("invoke", capability=scap, input=sin, timeout=60)
                if manifest.get("permissions"):
                    # Privileged tools without configured grants may return NOT_READY cleanly instead of crashing.
                    check("invoke answers cleanly (ok or NOT_READY without grant)",
                          r.get("ok") or (r.get("error") or {}).get("code") == "NOT_READY", r)
                else:
                    check("invoke succeeds", r.get("ok"), r.get("error"))
                bench["first_invoke_ms"] = round(ms, 2)
                reload_cap, reload_in = scap, sin
            else:
                reload_cap, reload_in = None, None
        bench["rss_loaded_mb"] = component_rss(comp)

        r, ms = comp.call("unload")
        check("unload succeeds", r.get("ok") and r["result"].get("loaded") is False, r)
        bench["unload_ms"] = round(ms, 2)
        time.sleep(0.3)
        bench["rss_after_unload_mb"] = component_rss(comp)
        if reload_cap is not None:
            r, ms = comp.call("invoke", capability=reload_cap, input=reload_in, timeout=120)
            if manifest.get("permissions"):
                check("invoke after unload reloads cleanly",
                      r.get("ok") or (r.get("error") or {}).get("code") == "NOT_READY", r)
            else:
                check("invoke after unload reloads transparently", r.get("ok"), r.get("error"))
            bench["reload_plus_invoke_ms"] = round(ms, 1)

        r, _ = comp.call("shutdown")
        code = comp.proc.wait(timeout=10)
        check("shutdown answers and exits with code 0", r.get("ok") and code == 0, code)
    except Exception as e:
        check("run completed without a protocol failure", False, f"{type(e).__name__}: {e}")
    finally:
        if comp.proc.poll() is None:
            comp.proc.kill()

    size = sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(directory) for f in fs)
    report = {
        "component": manifest["id"], "version": manifest["version"],
        "machine": {"platform": platform.platform(), "processor": platform.processor(), "cpu_count": os.cpu_count()},
        "when_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "disk_mb": round(size / 2**20, 2),
        "env_overrides": args.env,
        "passed": sum(c["pass"] for c in checks), "failed": sum(not c["pass"] for c in checks),
        "checks": checks, "bench": bench,
    }
    text = json.dumps(report, ensure_ascii=False, indent=2)
    if args.out:
        os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(text)
    for c in checks:
        print(("PASS " if c["pass"] else "FAIL ") + c["check"] + ("" if c["pass"] else f"  -> {c['detail']}"))
    print(json.dumps({k: v for k, v in bench.items() if k != "sample_output"}, ensure_ascii=False))
    return 1 if report["failed"] else 0


if __name__ == "__main__":
    sys.exit(main())
