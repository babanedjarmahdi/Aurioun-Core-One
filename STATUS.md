# Status (2026-11-17)

**The native Core is not built.** Installing the Rust toolchain on the development machine
was blocked by the permission system, and the machine has no C/C++ compiler. Everything
below that says "verified" was actually executed; nothing else is claimed.

## Verified (executed on the development machine, results in `benchmarks/results/this-machine/`)

- Component contract: manifest schema (`spec/component.schema.json`) and protocol
  (`spec/PROTOCOL.md`).
- `listing-rules` Expert (Node): 19/19 conformance checks.
- `listing-classifier` Expert (Python + ONNX Runtime, CPU): 19/19 conformance checks, in
  INT8 and FP32, with 1 and 4 threads.
- Lazy loading, unload/reload, error handling without model load, clean shutdown: covered
  by those checks.
- Two languages cooperating through one contract (Python and JavaScript).
- Conformance/benchmark tool (`tools/conformance/acp_check.py`, standard library only).
- Hardware probe (`tools/probe/cpu-probe.ps1`): run on the development machine.
- Ollama server reachable (0.33.3, no models installed); Hermes Agent 0.21.0 present with
  MCP client and server commands.

## Measured (development machine: i5-12400F, 16 GB, Windows 11; per call through the process boundary)

| Expert | Start to `hello` | Idle RSS | Load | Loaded RSS | 1 text p50 / p95 | 32 texts p50 | Throughput (32) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| listing-rules (Node) | 49 ms | 36 MB | 21 ms | 55 MB | 0.25 / 0.38 ms | 4.2 ms | 7,344 texts/s |
| listing-classifier INT8, 1 thread | 72 ms | 15 MB | 2,195 ms | 140 MB | 1.68 / 2.23 ms | 5.5 ms | 5,643 texts/s |
| listing-classifier FP32, 1 thread | 76 ms | 15 MB | 2,363 ms | 150 MB | 2.69 / 3.64 ms | 8.8 ms | 3,444 texts/s |
| listing-classifier INT8, 4 threads | 87 ms | 15 MB | 2,558 ms | 140 MB | 1.64 / 2.20 ms | 5.2 ms | 5,880 texts/s |

Disk: listing-classifier 19.3 MB (INT8 model 3.8 MB, FP32 15.2 MB), listing-rules 0.2 MB.
These are single runs of 200 iterations each, on a much faster CPU than the targets; they
say nothing about Machine A or B.

## Implemented but not verified

- `benchmarks/run-on-this-machine.ps1` (the laptop procedure): written, **never run**. The
  individual commands it chains were run by hand.

## Designed only (no code)

- The Core: registry, supervisor, scheduler, understanding, logic, planner/orchestrator,
  verification, memory, management API (`docs/ARCHITECTURE.md` section 3).
- Crash recovery, timeouts, resource limits, install/remove/rollback: specified in the
  protocol and on-disk layout, enforced by nothing yet.
- Ollama adapter and Hermes MCP adapter (`docs/INTEGRATIONS.md`).
- Training infrastructure for Aurioun. The existing `terraflow-mlm` repo trains the
  classifier; it is not yet packaged as a training backend.

## Not done

- Machine A (i5 6th gen HQ) and Machine B (i3 2nd gen): no measurements; neither machine
  was available. Instruction sets are to be read by the probe, not assumed.
- Python-vs-native comparison, memory-pressure and long-run stability tests, concurrency
  tests: need the Core.
- OCR, ASR, TTS, vision, video Experts: none exist. The files in the original project are
  placeholders (`docs/AUDIT.md`).
- Management GUI.

## Known limitations and debt

- The classifier Expert needs scikit-learn/SciPy only for TF-IDF, which costs ~125 MB and
  ~2 s. A native featuriser is the first optimisation to make.
- The classifier only ties a logistic-regression baseline and its abstention is unreliable
  (see the `terraflow-mlm` README).
- `vectorizer.joblib` is a pickle: only load Expert packages you trust.
- Unloading the Python Expert returns little memory to the OS (140 -> 134 MB); to reclaim
  it the supervisor must restart the process.
- ACP v1 has no binary payloads; image/audio Experts will need file-path or shared-memory
  inputs.
- The manifest schema is not yet enforced by a validator; the conformance tool checks only
  required fields.

## To unblock

Install Rust (rustup, `x86_64-pc-windows-gnu` toolchain, no Visual Studio needed), or
choose another language for the Core.
