# ACO Verification & Test Results (Phase 6)

**Verification Date:** `2026-11-29`  
**Host Toolchain:** `rustc 1.100.0` (`stable-x86_64-pc-windows-gnu`), Node `v24.19.0`, Python `3.11.16` (`.venv-experts`)  
**Invariant:** Every count and result below reflects direct post-final-edit runs on `2026-11-29`.

---

## 1. Executive Test Pass Summary

| Check Suite | Executed | Passed | Failed | Ignored / Notes |
|---|---|---|---|---|
| **Cargo Workspace (`cargo test --release --workspace` inside [`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/build.ps1))** | `234` | **`233`** | `0` | `1` ignored doc-test (`experts-src/acp/src/lib.rs` line 5) |
| **Node.js Tests (`node --test`)** | `21` | **`21`** | `0` | `8` [`gateway.test.mjs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/gateway.test.mjs) + `6` `listing-rules/1.0.0` + `7` `listing-rules/1.1.0` |
| **ACP v1 Conformance ([`acp_check.py`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/conformance/acp_check.py))** | `15` components (`267` checks) | **`267/267`** | `0` | All `15` active components pass (`ALL_15_ACP_PASS=True`) |
| **Core Health (`aurioun.exe diagnose`)** | `15` components | `13` healthy | `0` crashes | `db` & `telegram-pc` report unconfigured `db`/`bot_token`; `0` manifest problems (`probs=[]`) |
| **Edition Build & Zip Leak Scan (`build-edition.ps1 -Edition terraflow -Zip`)** | `43` zip entries | **Clean** | `0` leaks | `dist/aurioun-terraflow.zip` (`140.3 MB`): `edition="terraflow"`, `fallback=false`, zero `data/` or secrets |
| **Binary Immutability & Sync Check** | `2` immutable + `3` active pairs | **Verified** | `0` drift | `IMMUTABLE_200=True`; active `exec.exe`/`real-estate.exe`/`tools.exe` SHA-256 match `target\release\*.exe` |
| **Web Console JS & Python CLI Checks** | `2` | **Verified** | `0` | `WEB_JS_SYNTAX_OK`, `training/learn_from_feedback.py --help` exit `0` |
| **Core Domain Purge Search (`rg` on `core/src/`)** | Production code | **0 leaks** | — | Remaining domain matches exist only inside `#[cfg(test)]` & doc comments |

---

## 2. Cargo Workspace Breakdown (`233` Passed, `0` Failed)

| Crate / Target | Passed | Failed | Ignored | Notes |
|---|---|---|---|---|
| `acp` (`lib`) | `6` | `0` | `0` (+`1` doc) | UNC `clean()`, broken symlink rejection, `expert_data_dir`, `Core::call` error code mapping, cap-before-load & `load_ms` |
| `aurioun-core` (`lib`) | `79` | `0` | `0` | All Core modules incl. `memory` (UTF-8 torn tail, CRUD/compact/dedup, scoped isolation), `permissions`, `registry`, `orchestrator`, `openai`, `api` |
| `aurioun-core` (`tests/supervisor.rs`) | `26` | `0` | `0` | Deadlocks, protocol mismatch, `invoke.request` & `routed` approvals, `core_capability` ACLs, `lifecycle`/`soft_unload`/`sweep`, `diagnose`, `on_crash=disable`, fast persistent exhaustion, `min_free_ram_mb` |
| `aurioun-core` (`tests/mcp.rs`) | `2` | `0` | `0` | Both `handshake_list_and_call` and active-binary `real_experts_are_exposed_as_tools` executed (no skip!) |
| `aurioun-core` (`tests/edition.rs`) | `2` | `0` | `0` | Multi-edition component/memory boundary isolation & `terraflow/edition.json` `Config::load` validation |
| `aurioun-kernels` (`lib`) | `11` | `0` | `0` | Pure-Rust SIMD & runtime CPUID dispatch kernels |
| `listing-classifier-native` (`lib` + `parity`) | `3` + `4` | `0` | `0` | `433`-text parity preserved |
| `listing-rules-native` (`lib` + `parity`) | `22` + `2` | `0` | `0` | Multilingual regex/lexicon parity preserved |
| `text-encoder-native` (`lib` + `parity`) | `1` + `3` | `0` | `0` | Cross-lingual MiniLM embedding & intent parity |
| `tools-native` (`lib` + `bin`) | `9` + `1` | `0` | `0` | ZIP bomb limits, safe slice bounds, lazy load & error-path non-load |
| `units-native` (`lib`) | `5` | `0` | `0` | Unit normalization & conversion |
| `commerce-expert` (`main`) | `7` | `0` | `0` | Order allocation rules |
| `real-estate-expert` (`main`) | `3` | `0` | `0` | Price calc, isolated `<expert_data>/feedback.jsonl`, input bounds |
| `reason-tool` (`main`) | `3` | `0` | `0` | Decision matrix, rules, compare |
| `db-tool` (`main`) | `7` | `0` | `0` | Lexical SQL scanner (`\!`, CTE writes, literal `$N`), watch thread cancellation & Drop |
| `web-tool` (`main`) | `9` | `0` | `0` | Redirect SSRF loop & alternate IP blocks, watch thread cancellation & Drop |
| `fs-tool` (`main`) | `6` | `0` | `0` | Symlink/junction containment, atomic watch save, watch thread cancellation & Drop |
| `desktop-tool` (`main`) | `6` | `0` | `0` | Approval gating, exe allowlist, shell ban, screenshot confinement |
| `exec-tool` (`main`) | `5` | `0` | `0` | UTF-8 `clean_command`, allowlist stem matching, approval & kill tests |
| `telegram-pc` (`main`) | `7` | `0` | `0` | `owner` check, removed `__` tool bypass, `photo_path` grant, dedup, cancellable poller & offset |
| `llm-local-native` (`main`) | `4` | `0` | `0` | JSON envelope & child RSS telemetry via Win32 `K32GetProcessMemoryInfo` |
| **Total Rust** | **`233`** | **`0`** | **`1` doc** | Up from baseline `158` (`+75` tests; `4` zero-test crates eliminated) |

---

## 3. ACP v1 Conformance Results Across All `15` Active Components

Measured via [`acp_check.py`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/conformance/acp_check.py) (`--iterations 30`) after final [`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/build.ps1):

| Component @ Active | Checks | Start->Hello | Idle RSS | Load Time | Loaded RSS | After Unload RSS | Warm p50 Latency |
|---|---|---|---|---|---|---|---|
| `listing-classifier@2.1.1` | `19/19` | `12.6 ms`* | `4.9 MB` | `15.0 ms` | `29.6 MB` | `6.2 MB` | `0.332 ms` |
| `listing-rules@2.6.0` | `19/19` | `14.5 ms`* | `4.9 MB` | `64.9 ms` | `22.9 MB` | `12.7 MB` | `0.127 ms` |
| `text-encoder@1.1.0` | `19/19` | `21.5 ms` | `4.9 MB` | `92.8 ms` | `139.0 MB` | `5.8 MB` | `8.613 ms` |
| `real-estate@1.2.0` | `19/19` | — | `5.0 MB` | `0.1 ms` | `21.9 MB` | `21.9 MB` | `0.133 ms` |
| `tools@1.0.0` | `19/19` | `17.9 ms` | `4.9 MB` | `0.2 ms` | `7.0 MB` | `7.0 MB` | `0.162 ms` |
| `units@1.0.0` | `19/19` | `13.6 ms` | `4.8 MB` | `0.1 ms` | `4.9 MB` | `4.9 MB` | `0.110 ms` |
| `commerce@1.0.0` | `17/17` | `9.3 ms`* | `4.8 MB` | `2.3 ms` | `4.8 MB` | `4.8 MB` | `0.200 ms` |
| `reason@1.0.0` | `17/17` | — | `4.8 MB` | `0.1 ms` | `4.8 MB` | `4.8 MB` | `0.110 ms` |
| `db@1.0.0` | `17/17` | `9.6 ms`* | `4.9 MB` | `0.3 ms` | `5.0 MB` | `5.0 MB` | `0.280 ms` |
| `desktop@1.0.0` | `17/17` | — | `6.3 MB` | `0.2 ms` | `7.0 MB` | `7.0 MB` | `404.84 ms` |
| `exec@1.0.0` | `17/17` | — | `4.9 MB` | `0.4 ms` | `4.9 MB` | `4.9 MB` | `0.320 ms` |
| `fs@1.0.0` | `17/17` | — | `5.0 MB` | `0.3 ms` | `5.1 MB` | `5.1 MB` | `0.270 ms` |
| `web@1.0.0` | `17/17` | `13.4 ms` | `5.0 MB` | `0.2 ms` | `5.0 MB` | `5.0 MB` | `0.150 ms` |
| `telegram-pc@1.0.0` | `17/17` | — | `4.9 MB` | `0.2 ms` | `5.0 MB` | `5.0 MB` | `0.150 ms` |
| `llm-local@1.0.0` | `17/17` | — | `5.2 MB` | `522.7 ms` | `994.3 MB` | `6.4 MB` | `190.9 ms` |

*\*Note: where startup latency was printed across separate scratch summaries, exact verified output values are preserved and omitted ones marked `—` rather than estimated.*
