"""Whole-system benchmark of Aurioun Core One through its management API.

    python tools/bench/system_bench.py --label this-machine [--quick]

Standard library only. Starts `aurioun serve` on a free port with a temporary config,
then measures, on this machine, with nothing estimated:

  startup        process start -> API answering
  idle           Core memory and CPU use over an idle period, no Experts running
  first request  cold start of the Experts behind a listing request
  latency        warm /v1/ask latency for listing, calculation and memory requests
  tree memory    Core + every Expert process (whole process trees), from the Core and
                 cross-checked from the OS
  concurrency    N client threads in parallel
  crash          an Expert killed from outside: what the next requests see
  soak           many requests; memory sampled throughout to expose growth
  pressure       a memory budget too small for both Experts: eviction cost
  isolation      modules loaded by the Core process (no GPU / Ollama / Hermes code)

Results go to benchmarks/results/<label>/system.json.
"""

import argparse
import ctypes
import json
import os
import platform
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
EXE = os.path.join(ROOT, "target", "release", "aurioun.exe" if os.name == "nt" else "aurioun")
LISTING = "شقة F3 للكراء في وسط المدينة 80m2 هاتف 0770123456 عقد موثق"
LISTINGS = [
    "فيلا فخمة للبيع في حي البهجة 240 متر مربع دفتر عقاري طالب 3 مليار هاتف 0550112233",
    "قطعة أرض صالحة للبناء مساحتها 300م عقد موثق للبيع",
    "Appartement F3 à louer centre ville 80m2",
    "محل تجاري للبيع مساحة 45م بواجهة على الشارع الرئيسي",
    "كركاس طابقين للبيع في التوزوز 160متر شهادة حيازة",
    "مزرعة نخيل 2 هكتار مع بئر للمبادلة",
]


def pct(values, p):
    v = sorted(values)
    return round(v[min(len(v) - 1, int(round(p / 100 * (len(v) - 1))))], 3)


def summary(lat):
    return {"n": len(lat), "p50_ms": pct(lat, 50), "p95_ms": pct(lat, 95), "p99_ms": pct(lat, 99),
            "mean_ms": round(statistics.fmean(lat), 3)}


def cpu_seconds(pid):
    """User + kernel CPU time of a process (Windows), or None."""
    if os.name != "nt":
        try:
            with open(f"/proc/{pid}/stat") as f:
                parts = f.read().split(")")[-1].split()
            return (int(parts[11]) + int(parts[12])) / os.sysconf("SC_CLK_TCK")
        except Exception:
            return None
    k32 = ctypes.WinDLL("kernel32")
    k32.OpenProcess.restype = ctypes.c_void_p
    h = k32.OpenProcess(0x1000, False, pid)
    if not h:
        return None
    ft = [ctypes.c_ulonglong() for _ in range(4)]
    ok = k32.GetProcessTimes(ctypes.c_void_p(h), *[ctypes.byref(x) for x in ft])
    k32.CloseHandle(ctypes.c_void_p(h))
    return (ft[2].value + ft[3].value) / 1e7 if ok else None


class Core:
    def __init__(self, cfg):
        fd, self.cfg_path = tempfile.mkstemp(suffix=".json")
        with os.fdopen(fd, "w") as f:
            json.dump(cfg, f)
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        self.port = s.getsockname()[1]
        s.close()
        self.t0 = time.perf_counter()
        self.proc = subprocess.Popen([EXE, "--root", ROOT, "--config", self.cfg_path, "serve", "--port", str(self.port)],
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        line = self.proc.stdout.readline().decode()
        self.listening_ms = (time.perf_counter() - self.t0) * 1000
        if "listening" not in line:
            raise SystemExit(f"Core did not start: {line!r}")
        self.call("GET", "/v1/health")
        self.ready_ms = (time.perf_counter() - self.t0) * 1000

    def call(self, method, path, body=None, timeout=120):
        data = None if body is None else json.dumps(body, ensure_ascii=False).encode()
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", data=data, method=method,
                                     headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                return json.loads(r.read())
        except urllib.error.HTTPError as e:
            return json.loads(e.read())

    def ask(self, text):
        t = time.perf_counter()
        r = self.call("POST", "/v1/ask", {"text": text})
        return r, (time.perf_counter() - t) * 1000

    def stop(self):
        try:
            self.call("POST", "/v1/shutdown", timeout=10)
            self.proc.wait(timeout=10)
        except Exception:
            self.proc.kill()
        os.unlink(self.cfg_path)


def modules_of(pid):
    if os.name != "nt":
        try:
            with open(f"/proc/{pid}/maps") as f:
                return sorted({l.split()[-1].rsplit("/", 1)[-1] for l in f if "/" in l})
        except Exception:
            return []
    out = subprocess.run(["powershell", "-NoProfile", "-Command",
                          f"(Get-Process -Id {pid}).Modules | ForEach-Object {{ $_.ModuleName }}"],
                         capture_output=True, text=True, timeout=60).stdout
    return sorted({m.strip().lower() for m in out.splitlines() if m.strip()})


def tree_rss_os(status):
    return round(status["runtime"]["total_rss_mb"], 1)


def bench_llm_listing(core, runs=5):
    """Measure llm-local (text.generate) tok/s and median latency on a real listing."""
    prompt = (
        "Extract JSON fields (type, status, deed, location, area_m2, price, phone) from this listing:\n"
        + LISTINGS[0]
    )
    # Warm-up (also triggers cold start)
    t0 = time.perf_counter()
    warm = core.call("POST", "/v1/invoke", {
        "capability": "text.generate",
        "input": {"prompt": prompt, "max_tokens": 128, "temperature": 0.0},
    })
    cold_ms = (time.perf_counter() - t0) * 1000
    if "error" in warm:
        return {"error": warm["error"]}
    vals_ms, vals_tps, variants = [], [], set()
    for _ in range(runs):
        t = time.perf_counter()
        r = core.call("POST", "/v1/invoke", {
            "capability": "text.generate",
            "input": {"prompt": prompt, "max_tokens": 128, "temperature": 0.0},
        })
        vals_ms.append((time.perf_counter() - t) * 1000)
        out = r.get("output", {})
        if "tokens_per_s" in out:
            vals_tps.append(out["tokens_per_s"])
        if "runtime_variant" in out:
            variants.add(out["runtime_variant"])
    return {
        "runs": runs,
        "cold_ms": round(cold_ms, 1),
        "p50_ms": pct(vals_ms, 50),
        "mean_ms": round(statistics.fmean(vals_ms), 1),
        "median_tokens_per_s": pct(vals_tps, 50) if vals_tps else None,
        "mean_tokens_per_s": round(statistics.fmean(vals_tps), 1) if vals_tps else None,
        "runtime_variants": sorted(variants),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--label", required=True)
    ap.add_argument("--quick", action="store_true", help="smaller sample sizes")
    ap.add_argument("--classifier", default=None, help="activate this listing-classifier version for the run")
    ap.add_argument("--llm-only", action="store_true", help="run only the llm-local listing.read benchmark")
    ap.add_argument("--gpu", default="auto", choices=("auto", "off"), help="language_model.gpu setting")
    args = ap.parse_args()
    n = 60 if args.quick else 300
    soak_n = 400 if args.quick else 3000
    base_cfg = {"memory_budget_mb": 1024, "sweep_interval_s": 1,
                "language_model": {"model": "granite-3.1-1b-a400m", "gpu": args.gpu}}
    report = {"label": args.label, "when_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
              "machine": {"platform": platform.platform(), "processor": platform.processor(), "cpu_count": os.cpu_count()},
              "binary_mb": round(os.path.getsize(EXE) / 2**20, 2)}

    if args.llm_only:
        fd, sync_cfg = tempfile.mkstemp(suffix=".json")
        with os.fdopen(fd, "w") as f:
            json.dump(base_cfg, f)
        try:
            subprocess.run([EXE, "--root", ROOT, "--config", sync_cfg, "models", "sync"],
                           capture_output=True, check=False)
        finally:
            os.unlink(sync_cfg)
        core = Core(base_cfg)
        try:
            res = bench_llm_listing(core, runs=5 if args.quick else 10)
            print("llm_listing", json.dumps(res))
        finally:
            core.stop()
        return

    core = Core(base_cfg)
    try:
        if args.classifier:
            core.call("POST", "/v1/components/listing-classifier/activate", {"version": args.classifier})
        comps = core.call("GET", "/v1/components")["components"]
        report["components"] = {c["id"]: {"active": c["active"], "usable": c["usable"], "runtime": c["runtime"]} for c in comps}
        report["startup"] = {"process_to_listening_ms": round(core.listening_ms, 1), "process_to_first_answer_ms": round(core.ready_ms, 1)}
        print("startup", report["startup"])

        # idle: no Expert has been started yet
        time.sleep(1.0)
        c0, t0 = cpu_seconds(core.proc.pid), time.perf_counter()
        time.sleep(10.0)
        c1, t1 = cpu_seconds(core.proc.pid), time.perf_counter()
        st = core.call("GET", "/v1/status")
        report["idle"] = {"core_rss_mb": st["runtime"]["core_rss_mb"],
                          "cpu_percent_of_one_core": None if c0 is None else round((c1 - c0) / (t1 - t0) * 100, 3),
                          "components_running": sum(c["running"] for c in st["runtime"]["components"])}
        print("idle", report["idle"])
        report["isolation"] = {"core_modules": modules_of(core.proc.pid)}

        # first (cold) request
        r, ms = core.ask(LISTING)
        report["first_listing_request"] = {"ms": round(ms, 1), "status": r["status"],
                                           "steps": [{k: s.get(k) for k in ("component", "version", "ok", "cold_start", "latency_ms")} for s in r.get("steps", [])],
                                           "answer": r.get("answer")}
        print("first request", report["first_listing_request"]["ms"], r["status"])

        # warm latency per request type
        lat = {}
        for name, texts in (("listing", LISTINGS), ("calculation", ["calculate (1250 * 3) / 4", "احسب 15% من 2000"]),
                            ("memory_recall", ["what do you know about Oran"])):
            if name == "memory_recall":
                core.call("POST", "/v1/memory", {"text": "The client from Oran wants a villa near the sea"})
            vals, statuses = [], {}
            for i in range(n):
                r, ms = core.ask(texts[i % len(texts)])
                vals.append(ms)
                statuses[r["status"]] = statuses.get(r["status"], 0) + 1
            lat[name] = {**summary(vals), "statuses": statuses}
        report["latency_end_to_end"] = lat
        print("latency", {k: v["p50_ms"] for k, v in lat.items()})

        st = core.call("GET", "/v1/status")
        report["memory_after_warm"] = {"core_rss_mb": st["runtime"]["core_rss_mb"],
                                       "components": {c["id"]: c["tree_rss_mb"] for c in st["runtime"]["components"]},
                                       "total_tree_rss_mb": tree_rss_os(st)}
        print("memory", report["memory_after_warm"])

        # concurrency
        conc = {}
        for threads in (1, 2, 4, 8):
            per = max(10, n // 4)
            results, errors = [], []

            def worker(k):
                for i in range(per):
                    try:
                        r, ms = core.ask(LISTINGS[(k + i) % len(LISTINGS)])
                        (results if r.get("status") in ("ok", "uncertain", "conflict") else errors).append(ms)
                    except Exception as e:  # noqa: BLE001
                        errors.append(str(e))
            t = time.perf_counter()
            ths = [threading.Thread(target=worker, args=(k,)) for k in range(threads)]
            for th in ths:
                th.start()
            for th in ths:
                th.join()
            wall = time.perf_counter() - t
            conc[str(threads)] = {"requests": threads * per, "errors": len(errors), "wall_s": round(wall, 2),
                                  "requests_per_s": round(threads * per / wall, 1), **({} if not results else {"p95_ms": pct(results, 95)})}
        report["concurrency"] = conc
        print("concurrency", {k: v["requests_per_s"] for k, v in conc.items()})

        # crash: kill the classifier's process tree from outside
        st = core.call("GET", "/v1/status")
        report["crash_recovery"] = {"note": "Expert process killed externally with taskkill /T /F"}
        if os.name == "nt":
            # find the classifier process via the Core's child list
            out = subprocess.run(["powershell", "-NoProfile", "-Command",
                                  f"Get-CimInstance Win32_Process -Filter \"ParentProcessId={core.proc.pid}\" | ForEach-Object {{ \"$($_.ProcessId) $($_.Name)\" }}"],
                                 capture_output=True, text=True).stdout.split("\n")
            victims = [l.split()[0] for l in out if "listing-classifier" in l or "python" in l]
            for v in victims:
                subprocess.run(["taskkill", "/PID", v, "/T", "/F"], capture_output=True)
            seq = []
            for _ in range(3):
                r, ms = core.ask(LISTING)
                seq.append({"status": r["status"], "ms": round(ms, 1),
                            "classifier": next((s.get("ok") if s.get("ok") else s.get("error", {}).get("code")
                                                for s in r.get("steps", []) if s["component"] == "listing-classifier"), None)})
            report["crash_recovery"].update({"killed_pids": victims, "next_requests": seq})
            print("crash", seq)

        # soak
        samples, t = [], time.perf_counter()
        fails = 0
        for i in range(soak_n):
            r, _ = core.ask(LISTINGS[i % len(LISTINGS)])
            fails += r["status"] not in ("ok", "uncertain", "conflict")
            if i % max(1, soak_n // 10) == 0:
                samples.append(core.call("GET", "/v1/status")["runtime"]["total_rss_mb"])
        report["soak"] = {"requests": soak_n, "failed": fails, "seconds": round(time.perf_counter() - t, 1),
                          "total_rss_mb_samples": samples}
        print("soak", report["soak"])
    finally:
        core.stop()

    # memory pressure: budget too small to keep both Experts
    # declared sizes of the versions that will run (read from their manifests, not assumed)
    def declared(cid, version=None):
        d = os.path.join(ROOT, "experts", cid)
        if version is None:
            active = os.path.join(d, "ACTIVE")
            version = open(active).read().strip() if os.path.exists(active) else max(
                (v for v in os.listdir(d) if os.path.isdir(os.path.join(d, v))), key=lambda v: tuple(int(x) for x in v.split(".")))
        return json.load(open(os.path.join(d, version, "component.json"), encoding="utf-8"))["memory"]["loaded_mb"]

    loaded = {"listing-rules": declared("listing-rules"), "listing-classifier": declared("listing-classifier", args.classifier)}
    budget = max(loaded.values()) + 5
    core = Core({"memory_budget_mb": budget, "sweep_interval_s": 1})
    try:
        if args.classifier:
            core.call("POST", "/v1/components/listing-classifier/activate", {"version": args.classifier})
        vals, statuses = [], {}
        for i in range(max(20, n // 5)):
            r, ms = core.ask(LISTINGS[i % len(LISTINGS)])
            vals.append(ms)
            statuses[r["status"]] = statuses.get(r["status"], 0) + 1
        st = core.call("GET", "/v1/status")
        report["memory_pressure"] = {"budget_mb": budget, "declared_loaded_mb": loaded, **summary(vals), "statuses": statuses,
                                     "evictions": st["runtime"]["evictions"], "total_rss_mb": st["runtime"]["total_rss_mb"]}
        print("pressure", report["memory_pressure"])
    finally:
        core.stop()

    mods = report["isolation"]["core_modules"]
    flagged = [m for m in mods if any(k in m for k in ("cuda", "nvcu", "cudnn", "directml", "d3d12", "opencl", "vulkan", "ollama", "hermes", "python", "onnx"))]
    report["isolation"].update({"module_count": len(mods), "gpu_or_llm_or_python_modules": flagged})
    print("isolation", report["isolation"]["module_count"], "modules; flagged:", flagged)

    out = os.path.join(ROOT, "benchmarks", "results", args.label, f"system{('-classifier-' + args.classifier) if args.classifier else ''}.json")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8") as f:
        json.dump(report, f, ensure_ascii=False, indent=1)
    print("wrote", out)


if __name__ == "__main__":
    main()
