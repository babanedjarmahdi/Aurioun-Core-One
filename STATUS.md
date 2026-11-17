# Status (2026-11-17)

Every "verified" item below was executed on the development machine (Intel i5-12400F,
16 GB, Windows 11, no GPU used). Nothing has run on the two target laptops yet.

## Verified (built, tested, and measured)

| Component | Evidence |
| --- | --- |
| Native Core `aurioun` (Rust, 1.1 MB): registry, supervisor, scheduler, understanding, logic, planner/orchestrator, verification, memory, management API, CLI | 27 unit + 17 integration tests; system benchmark |
| Process isolation (Windows Job Objects): whole-tree kill, hard memory ceiling, no crash dialogs | tests: grandchild killed with its parent; 600 MB runaway stopped at 128 MB |
| Crash recovery, deadlines, circuit breaker | tests + benchmark: Expert killed externally, next request `partial`, the one after `ok` |
| Memory budget with LRU eviction, atomic admission | tests (incl. 20 rounds of simultaneous cold starts); benchmark under a 60 MB budget |
| Install / activate / rollback / remove / enable / disable (atomic file operations) | integration tests |
| Output verification against manifest schemas; reconciliation reporting agreement, conflict, uncertainty | unit + end-to-end |
| Runs without Ollama, Hermes or a GPU | tests run with no Experts at all; the Core process loads 13 system modules, none GPU, Ollama, Hermes, Python or ONNX |
| `listing-classifier` 2.0.0 (native Rust) | 19/19 protocol checks; parity with PyTorch on 433 texts (max probability difference 4.2e-7, 0 changed predictions) on the SSE2, AVX and AVX2+FMA kernels |
| `listing-classifier` 1.0.0 (Python, kept) | 19/19 protocol checks |
| `listing-rules` 1.0.0 (Node) | 19/19 protocol checks; 6 unit tests |
| MCP server (`aurioun mcp`) | 2 tests; OpenCode reports it connected; Hermes Agent 0.21.0 reported "Connected, Tools discovered: 8" (registration since lost: Hermes was reinstalled) |
| Web console (served at `/`, TerraFlow CRM design) | used in the browser: requests, Experts, memory, system pages; Arabic/English, light/dark |
| API caller checks (Host, Origin, JSON content type) | unit test + probes: own origin 200, foreign origin / host 403 |
| OpenAI-compatible chat endpoint for OpenCode | 5 unit tests; OpenCode 1.19.6 sessions: listing, calculation, memory, refusal; title requests not executed |
| Build and packaging (`build.ps1 -Package`) | zip unpacked into an unrelated folder and run from there |

## Implemented but not verified

- `benchmarks/run-on-this-machine.ps1` (the laptop procedure): not run end to end; every
  command it chains was run individually.
- Hermes using Aurioun's tools inside a conversation. Needs Hermes' model provider (paid
  or external), not run.
- Linux and macOS code paths (process isolation falls back to killing the direct child):
  compiled for Windows only.
- Execution on CPUs without AVX2: the binaries target baseline x86-64 and every
  AVX/AVX2 path sits behind a CPUID check, and the SSE2 and AVX kernels were forced and
  tested here. They have not run on such a CPU.

## Designed only (no code)

- Ollama adapter (`docs/INTEGRATIONS.md`): no model is installed in Ollama, so nothing to verify against.
- A fuller graphical management interface (the web console covers the main operations).
- Binary payloads in the protocol (needed for image, audio and video Experts).
- Packaging `terraflow-mlm` training as a reusable training backend component.

## Not done

- Measurements on Machine A (i5 6th gen HQ) and Machine B (i3 2nd gen).
- OCR, ASR, TTS, vision, video Experts. None exist; the old project's files are placeholders.

## Known limitations

- **Understanding is deterministic.** It recognises the Core's own intents (calculate,
  remember, recall, capabilities) and routes by vocabulary declared in Expert manifests.
  Anything else is answered with `abstained`, by design. No language model is involved.
- **The classifier's quality is unchanged.** 2.0.0 reproduces 1.0.0 exactly, faster and
  smaller. It still only ties a logistic-regression baseline (see the terraflow-mlm repo).
- **Benchmark labels contain errors.** Six locked-benchmark / validation records written
  in French are mislabelled (e.g. "acte notarié et livret foncier" labelled
  `non_specifie`, a monthly rental labelled for sale). Deed-type scores of around 0.70 on
  the locked set are partly label error. The benchmark was not edited.
- **The Node rule Expert is the largest memory user** (65 MB, mostly the Node runtime).
- **Warm request latency has a tail.** p50 is 1-2 ms, but p95 is 15-25 ms even for a pure
  calculation. 15.6 ms is the Windows timer tick, so the cause is probably on the HTTP
  path; not investigated.
- **No authentication on the management API.** It binds to 127.0.0.1 only and refuses requests from other websites (Host / Origin / content-type checks), but any local program can call it.
- **The Python Expert's model file is a pickle** (`vectorizer.joblib`): load only trusted
  packages. The native Expert reads JSON and raw floats only.
- **Hard memory ceiling.** It applies to committed memory (Windows Job Object), which can
  be far above the working set. The Python stack committed 827 MB until BLAS threads were
  limited to 1.

## Technical debt

- `supervisor.rs` keeps one process per component and single-flight calls. Manifests
  already declare `concurrency`, but values above 1 are not honoured yet.
- The supervisor's memory budget uses declared `loaded_mb`, not live RSS.
- Rule Expert code is the original JavaScript with targeted fixes; porting it to Rust
  would remove the Node runtime (65 MB) from the default installation.
- The memory provider rebuilds its index from the JSONL file on first use; there is no
  compaction or deletion.
- Model files are committed to git (classifier 1.0.0: 20 MB, 2.0.0: 17 MB). Fine for a
  private repository; a model store is preferable once there are more models.
