# Aurioun Core One (ACO) — Final Engineering Report & Handover

**Mission Status:** **`PARTIALLY COMPLETE`** *(All in-scope architectural, security, lifecycle, memory, ACP, Edition, verification, and documentation deliverables `T0.0..T7.3` are implemented and verified post-final-edit; completion to `100%` depends on explicit User Governance Gates `TG-1..TG-5` and off-host target hardware/OS field runs.)*  
**Date:** `2026-11-29`  
**Host Toolchain:** `rustc 1.100.0` (`stable-x86_64-pc-windows-gnu`, no C compiler), Node `v24.19.0`, Python `3.11.16` (`.venv-experts`)

---

## 1. Executive Summary

This mission aligned Aurioun Core One (ACO) with its established modular architecture ("Core as the Maestro", sovereign Experts, process-isolated ACP v1 components, hybrid 3-tier governed memory, and isolated Editions) without rewriting Core, breaking ACP v1 compatibility, adding unapproved C dependencies, or bypassing human approval gates:

- **Core Decoupled from Domain Logic:** Every hardcoded domain regex, unit prefix list, non-starter compound, sentinel string (`"looking_for"`, `"non_specifie"`), and domain prompt was removed from production `core/src/` modules into component manifests (`manifest.rs`), with **zero accuracy loss** (`0.893 / 0.950 / 0.848` intents, `0.955` routing, `0.847` retrieval R@10).
- **Security & Containment Hardened End-to-End:** Closed `/files/` traversal, component `{id}` traversal, eval label `.`/`..`, HTTP header bounds, unredacted `DB` passwords in `GET /v1/config`, `invoke.request` privilege escalation, `Engine::run_route` approval bypass, TOCTOU `take_pending()` races, `db-tool` `\!` / CTE / `$n` bypasses, `web-tool` HTTP redirect SSRF, `acp`/`fs` dangling symlink & UNC normalization bugs, `desktop`/`exec` unapproved mutating execution & screenshot confinement, `telegram-pc` owner bypass / `__` tool routing / ungranted `photo_path` / notification dedup, `tools-native` ZIP bomb inflate, `gateway.mjs` post-auth throttling & IP spoofing, and `build-edition.ps1 -Zip` secret leaks.
- **Deadlocks Eliminated & Lifecycle State Machine Completed:** Fixed all 3 confirmed deadlocks (`A -> B -> A` cycle guard, non-blocking `Supervisor::status()`, `core.ask` depth/`stack` propagation), implemented `installed` / `started_idle` / `loaded` / `active` lifecycle telemetry, two-stage ACP `unload` idle sweep, cancellable background watcher/poller threads (`fs`, `web`, `db`, `telegram-pc`), fast non-evictable `persistent` budget failure, and strict `min_free_ram_mb` admission enforcement.
- **Hybrid 3-Tier Memory & Edition Boundaries Established:** Upgraded `FileMemory` with UTF-8 torn-line/newline crash recovery, `(len, mtime)` cross-process reload sync, `delete`/`update`/`compact`, deduplication, pre-filter BM25/cosine search, `edition`/`tenant_id`/`user_id`/`session_id`/`domain`/`component`/`tier` isolation, and `core_capability` ACL auditing. Added validated `Config::edition`, Edition-namespaced memory storage, and offline-safe `terraflow` configuration.

---

## 2. Verification Summary (All Executed After Final Code Edit)

| Verification Gate | Result | Scope & Exact Counts |
|---|---|---|
| `cargo test --release --workspace` (via [`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/build.ps1)) | **PASS** | **`233` passed, `0` failed**, `1` ignored doc-test (`acp/src/lib.rs`); zero test regressions across all 18 crates (`+75` tests vs baseline `158`) |
| `node --test` | **PASS** | **`21` passed, `0` failed** (`8` `gateway.test.mjs`, `6` `listing-rules/1.0.0`, `7` `listing-rules/1.1.0`) |
| [`acp_check.py`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/conformance/acp_check.py) | **PASS** | **`15/15` active components pass** (`ALL_15_ACP_PASS=True`: `19/19` on 6 text-batch components, `17/17` on 9 scalar/tool components) |
| `aurioun.exe diagnose` | **PASS** | `13/15` healthy (`19.2`–`540.4 ms`); `db` & `telegram-pc` cleanly report missing DB/bot config; `0` manifest problems |
| `eval/run.py --label alignment-verify` | **PASS** | Exact `0.000` delta vs `full-2026-11-24.json` across `retrieval`, `intents`, `routing` |
| `system_bench.py --label alignment-verify --quick` | **PASS** | Startup `68.5 ms`, idle Core `9.3 MB`, warm listing `2.995 ms` (`p50`), `400`-req soak `0` failures (`279.4 MB` flat), crash recovery `ok`, `13` Core DLLs |
| [`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/build.ps1) & [`build-edition.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/build-edition.ps1) | **PASS** | `IMMUTABLE_200=True`; active `exec`/`real-estate`/`tools` SHA-256 synchronized; `dist/aurioun-terraflow.zip` (`43` entries) `0` leaks |

---

## 3. Explicit Exclusions, Blocked Governance Gates & Remaining Risks

1. **Blocked User Approval Gates (`TG-1..TG-5` — NOT altered unilaterally):**
   - **`TG-1` (`DEC-015`):** Branch reconciliation across `main` (`core/src/actions.rs`), `wt-area` (`listing-rules 2.7.0`), declared-missing `shell.script` in `exec/1.0.0/component.json`, and permissive defaults in `config/aurioun.json`. Pre-alignment snapshots preserved safely in conversation scratch (`pre-alignment-baseline.patch`, `wt-area-diff.patch`).
   - **`TG-2` (`DEC-012`):** Adopting in-process C/SQLite crates (`rusqlite`) requires installing MSVC or working GCC/`dlltool` across build hosts; pure-Rust hardened `FileMemory` was retained cleanly.
   - **`TG-3` (`DEC-014`):** `desktop/1.0.0` & `exec/1.0.0` keep `"kind": "expert"` pending decision on whether stateless privileged OS tools move to `"tool"` behind an assistant dispatcher or specialized kind.
   - **`TG-4` (`DEC-017`):** Loopback HTTP API (`127.0.0.1:7311`) retains backwards-compatible unauthenticated local default alongside host/Origin/traversal/redaction fixes until local tooling (`eval`, `benchmarks`, OpenCode) migrates cleanly to bearer auth.
   - **`TG-5` (`DEC-016`):** Model retraining, `listing-classifier` `2.1.1` vs `2.0.0` revert, and Darija encoder replacement remain deferred pending clean offline training datasets (`RE-Gold-v1`).
2. **Unverified Host/Hardware Profiles (Honest Qualification):**
   - **Target Laptops (`Machine A` / `Machine B`):** Not runnable locally. Warm active process-tree RSS (`276.6 MB`) shows a tight `160 MB` budget on 4 GB Machine B cannot hold `text-encoder` (`140 MB`) + experts simultaneously without LRU thrashing (`~146 ms/req`).
   - **Non-Windows POSIX Runtime:** `osproc.rs` process-group (`process_group(0)` / `-pgid`) cleanup compiles for Unix targets but is untested on live Linux/macOS machines.
   - **External Network Integrations:** Live Telegram Bot API long-polling & remote PostgreSQL server tests require live external credentials.
3. **Minor Compiler Dead-Code Warnings:** Two unused private helper warnings remain (`exec-tool/src/main.rs:404` `allowed`, `web-tool/src/main.rs:137` `host_of`); `clippy`, `rustfmt`, and `cargo-audit` are unavailable in the local GNU Rust toolchain.

---

## 4. Recommended Next Actions

1. Review and approve/decide **`TG-1..TG-5`** in [`ACO_DECISION_REGISTER.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_DECISION_REGISTER.md) (especially disposition of `wt-area` `listing-rules 2.7.0`, `exec:shell.script`, and `TG-4` API auth).
2. Copy `dist/aurioun-core-one.zip` (built after alignment with `build.ps1 -Package`) to **Machine A** & **Machine B** and execute `benchmarks/run-on-this-machine.ps1` to measure actual field budgets.
3. Reconcile git branch merges and remove unused helper warnings in `exec-tool` / `web-tool` once `TG-1` is approved.
