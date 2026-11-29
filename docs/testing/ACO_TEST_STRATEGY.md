# ACO Test Strategy (Phase 6)

**Scope:** Reproducible verification across Rust Core (`aurioun-core`), ACP v1 SDK (`acp`), Pure-Rust SIMD kernels (`aurioun-kernels`), all 15 active components, Node edition gateway & legacy rule packs, CLI/HTTP/MCP/OpenAI surfaces, memory crash/isolation invariants, and evaluation suites.

---

## 1. Test Layers & Coverage Map

| Layer | Suite / Command | Targets Verified |
|---|---|---|
| **Core Unit Tests** | `cargo test --release -p aurioun-core --lib` (`79` tests) | Understanding, planner DAG splitting & word-boundary substitution, orchestrator accuracy/conflict/abstention/fallback, schema validation, model catalog hardware selection, API path/header security & DB redaction, `FileMemory` UTF-8 recovery/CRUD/compact/scoping, permission grants & concurrent atomic approvals, registry traversal & dependency checks |
| **Core Integration Tests** | `cargo test --release -p aurioun-core --test supervisor --test mcp --test edition` (`30` tests: `26` supervisor + `2` mcp + `2` edition) | Process isolation, Job Object memory limits & grandchild tree kill, `hello` protocol `1` check, `A -> B -> A` cycle guard, non-blocking `core.status` & `core.ask` under `max_concurrency = 1`, `invoke.request` impersonation prevention, `core_capability` ACLs (`approvals`, `events`, `recall`, `remember`), lifecycle state machine (`installed` -> `loaded` -> `started_idle` -> `installed`), `diagnose()` persistent preservation, `on_crash = "disable"`, `admit()` fast persistent exhaustion & `min_free_ram_mb` enforcement, real MCP tool handshake/execution against active `2.1.1`/`2.6.0` natives, multi-edition boundary isolation |
| **Component Unit & Parity Suites** | `cargo test --release --workspace` (`233` Rust tests total across `18` workspace crates) | Security containment (`db-tool` `\!`/CTE/`$n`, `web-tool` redirect SSRF & alt IPs, `desktop-tool` approval gates & exe allowlist, `exec-tool` allowlist & UTF-8 cleanup, `telegram-pc` owner check/no `__` bypass/`photo_path` grant, `tools-native` ZIP bomb & lazy state, `acp` UNC/`inside()`/cap-before-load/`load_ms`, `real-estate` isolated `feedback.jsonl` & abstain, `llm-local` JSON/RSS); cancellable watcher & poller lifecycle tests (`fs-tool`, `web-tool`, `db-tool`, `telegram-pc`); parity suites (`listing-classifier-native`, `listing-rules-native`, `text-encoder-native`) |
| **JavaScript Tests** | `node --test tools/edition/gateway.test.mjs experts/listing-rules/1.0.0/test/rules.test.mjs experts/listing-rules/1.1.0/test/rules.test.mjs` (`21` tests) | Edition gateway pre-auth throttling (`429`), trusted proxy `X-Forwarded-For`, auth lockout, `--new-token` CLI; Node `1.0.0` / `1.1.0` rules |
| **ACP v1 Conformance** | `.venv-experts\Scripts\python.exe tools/conformance/acp_check.py experts/<id>/<active>` | All `15` active components: manifest fields/schemas, `hello` identity/capabilities, `health` lazy loading (`loaded: false`), `BAD_REQUEST` on unknown op & malformed JSON, `UNKNOWN_CAPABILITY` without triggering `load()`, `INVALID_INPUT` / permission `NOT_READY`, `load`/`invoke`/`unload`/`shutdown` exit `0` |
| **Core Health & Schema Audit** | `target\release\aurioun.exe diagnose`, `tools/edition/build-edition.ps1 -Edition terraflow -Zip` | Real Core spawn & health across all `15` installed active components; zip leakage scan (`0` files under `data/` or `gateway-token`) |
| **Eval Suites** | `.venv-experts\Scripts\python.exe eval/run.py --label alignment-verify --suites retrieval,intents,routing` | Zero regression on retrieval (`n=36`), intents (`handwritten`, `frozen`, `questions`), and routing (`n=22`) |
| **System Benchmark** | `.venv-experts\Scripts\python.exe tools/bench/system_bench.py --label alignment-verify --quick` | Startup, idle RSS, cold/warm end-to-end latency, process tree RSS, concurrency scaling, crash recovery, 400-request soak stability, budget pressure eviction, Core DLL isolation |

---

## 2. Explicit Environmental & Governance Exclusions

- **Target Hardware Profiles (`Machine A` / `Machine B`):** Physical runs on target i5 6th-gen HQ and i3 2nd-gen 4 GB laptops cannot be executed in this single-host workspace and remain qualified for field execution using [`benchmarks/run-on-this-machine.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/benchmarks/run-on-this-machine.ps1).
- **Non-Windows Runtime Execution:** [`core/src/osproc.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/osproc.rs) POSIX process-group isolation compiles and is structured behind `#[cfg(not(windows))]`, but live Linux/macOS execution is not runnable on this Windows host.
- **External Network / Credentialed Services:** Live Telegram Bot API long-polling and external PostgreSQL server calls require user credentials/network (`permissions.net.enabled` / `permissions.db.enabled`); logic & ACLs are verified offline via unit & fixture tests.
- **User Governance Gates (`TG-1..TG-5`):** Retraining models, mutating `ACTIVE` pins, adding C crates (`rusqlite`), removing `shell.script` from `exec/1.0.0/component.json`, or breaking default loopback HTTP behavior stay out of test expectations unless approved.
