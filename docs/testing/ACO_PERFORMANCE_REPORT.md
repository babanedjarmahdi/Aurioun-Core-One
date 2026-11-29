# ACO Performance & Resource Validation Report (Phase 7)

**Measurement Date:** `2026-11-29`  
**Host Profile:** Windows (`Windows-10-10.0.26300-SP0`), `Intel64 Family 6 Model 151 Stepping 2` (i5-12400F class, `12` logical CPUs, `16,237.4 MB` physical RAM, `4,701.2 MB` free at test time)  
**Raw Measurement Source:** [`benchmarks/results/alignment-verify/system.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/benchmarks/results/alignment-verify/system.json) & ACP per-component reports (`tools/conformance/acp_check.py --iterations 30`)

---

## 1. Whole-System Benchmark (`system_bench.py --label alignment-verify --quick`)

| Metric | Observed Measurement (`alignment-verify/system.json`) | Notes / Comparison |
|---|---|---|
| **Core Binary Size** | `3.39 MB` | Compiled statically with pure-Rust deps (`serde`, `serde_json`, `regex`) |
| **Core Startup** | `68.5 ms` to listening; `87.6 ms` to first answer | Includes scanning 15 components + persistent component startup (`fs`) |
| **Idle State (Core + Persistent `fs`)** | Core `9.3 MB` RSS (`components_running: 1`), CPU `0.0%` | `fs` persistent watcher starts automatically cleanly on `serve` |
| **Core Process Isolation** | `13` Windows DLLs loaded; **0** Python/GPU/Ollama/Hermes modules | Pure-Rust boundary maintained |
| **Cold First Listing Request** | `152.8 ms` (`status: ok`) | Cold-starts `listing-classifier@2.1.1` (`63.75 ms`), `listing-rules@2.6.0` (`101.54 ms`), `real-estate@1.2.0` (`140.34 ms`) |
| **Warm `/v1/ask` Latency (`n=60`)** | Listing `p50 2.995 ms` (`mean 7.322 ms`, `p95 25.817 ms`), Calc `p50 1.390 ms` (`p95 20.396 ms`), Memory Recall `p50 6.931 ms` (`p95 27.249 ms`) | `60/60 ok` across all 3 suites; p95 reflects Windows ~15.6 ms timer quantum on local sockets |
| **Whole-Tree Memory (Warm Active Set)** | Total `276.6 MB`: Core `20.9 MB`, `text-encoder` `146.7 MB`, `listing-classifier` `37.1 MB`, `listing-rules` `30.0 MB`, `real-estate` `29.2 MB`, `fs` `12.7 MB` | Measured via Win32 Job Objects / snapshot across entire child process trees |
| **Concurrency Scaling (`1 / 2 / 4 / 8` threads)** | `227.7 / 254.1 / 369.8 / 662.0 req/s` (`0` errors across all levels; p95 `4.41 / 25.06 / 26.68 / 25.46 ms`) | Lock-free/non-blocking `Slot::state` & admission serialization verified |
| **External Crash Recovery** | Kill (`taskkill /T /F` PID `192`): next req `9.5 ms` (`partial`, `CRASHED`), second `36.1 ms` (`ok`, respawned), third `13.4 ms` (`ok`) | Process tree containment + automatic supervised recovery |
| **Soak Test (`400` requests in `3.9 s`)** | `0` failed; RSS samples `[278.6, 279.4, 279.4, ...]` MB (`0.0 MB` drift after sample 2) | Flat steady-state memory |
| **Tight Memory Pressure (`memory_budget_mb = 35`)** | `29` evictions over `20` requests (`p50 145.64 ms`, `p95 182.25 ms`, RSS capped at `61.3 MB`) | Note `real-estate` static `29.2 MB` + `listing-classifier` `30 MB` forces continuous LRU eviction under `35 MB` ceiling |

---

## 2. Lifecycle Unload & Admission Behavior Impact

- **Soft ACP `unload` Reclaim (`llm-local@1.0.0` & `text-encoder@1.1.0`):**
  - `llm-local`: `994.3 MB` loaded RSS drops to **`6.4 MB`** after ACP `unload` (in `~42.6 ms` when unloaded cleanly) while keeping the warm IPC handle alive (`started_idle`).
  - `text-encoder`: `139.0 MB` loaded RSS drops to **`5.8 MB`** after `unload`.
  - `listing-classifier`: `29.6 MB` drops to **`6.2 MB`**; `listing-rules`: `22.9 MB` drops to **`12.7 MB`**.
- **Fast Non-Evictable Budget Exhaustion (`admit()` fix `T4.2`):** Eliminated `startup_timeout_ms` (`2–10s`) busy-wait polling when committed memory is held strictly by `persistent` components — verified fast `RESOURCE_EXHAUSTED` rejection in `<2s` (`tests/supervisor.rs`).

---

## 3. Target Hardware & Unmeasured Profiles Qualification

- **Machine A (i5 6th-gen HQ / 8 GB) & Machine B (i3 2nd-gen / 4 GB):** **NOT MEASURED** on physical target hardware in this environment. Importantly:
  - Under the host profile with persistent `fs` (`~12.7 MB`), `real-estate` (`~29 MB`), `listing-classifier` (`~37 MB`), `listing-rules` (`~30 MB`), and `text-encoder` (`~147 MB`), peak active tree RSS reaches `~277 MB`.
  - Therefore, a strict `160 MB` budget (`docs/CONFIGURATION.md` suggested Machine B profile) cannot hold `text-encoder` (`140 MB`) concurrently with other active experts without constant LRU eviction (`~146 ms/req` under thrash, or `RESOURCE_EXHAUSTED` if `text-encoder` exceeds budget).
- **Linux/macOS (`#[cfg(not(windows))]`):** POSIX `process_group(0)` + `-pgid` tree kill compiles into [`osproc.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/core/src/osproc.rs), **untested at runtime** on non-Windows OSes.
