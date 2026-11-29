# ACO Implementation Decision Register Index

**Canonical Register (Phase 3 Baseline):** [`docs/architecture/ACO_DECISION_REGISTER.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/docs/architecture/ACO_DECISION_REGISTER.md)  
**Policy:** Unresolved and proposed governance decisions (`DEC-012`..`DEC-017`) remain explicitly separated from implemented Phase 5 alignment fixes and are never silently upgraded to `APPROVED`.

---

## Status Summary After Phases 5–7 Alignment (`2026-11-29`)

| Decision ID | Decision Summary | Baseline Status | Post-Alignment Implementation Status |
|---|---|---|---|
| `DEC-001` | Native Rust Core + ACP v1 Stdio JSONL Isolation | `APPROVED` | Aligned (`tools-native`, `acp::serve_io`, `hello.protocol==1`, 15/15 `acp_check.py`) |
| `DEC-002` | Keep Rules/Classifier, Exclude Canned Placeholders | `APPROVED` | Preserved (`real-estate`, `listing-rules`, `listing-classifier`, `text-encoder`) |
| `DEC-003` | Windows Job Objects + Tree Kill + Memory Ceiling | `APPROVED` | Preserved on Windows; POSIX `process_group(0)`/`-pgid` added in `osproc.rs` (POSIX runtime unverified) |
| `DEC-004` | Pure-Rust SIMD Kernels (`SSE2`/`AVX`/`AVX2+FMA`) | `APPROVED` | Preserved (`11` kernel tests + classifier/encoder parity pass) |
| `DEC-005` | Immutable Side-by-Side Component Versioning | `APPROVED` | Aligned (`build.ps1` copies only into `ACTIVE` by default; `IMMUTABLE_200=True`) |
| `DEC-006` | Optional Local MoE Model (`llm-local` + `llama.cpp`) | `APPROVED` | Aligned (RSS telemetry + non-object guards + 4 crate tests added) |
| `DEC-007` | Core Maestro Boundary + ACP `call`/`event` | `APPROVED` | Aligned (zero domain literals in `core/src/` production code; deadlocks fixed) |
| `DEC-008` | Accuracy Resolution (`0.05`) + Manifest Routing Shield | `APPROVED` | Aligned (moved shield regexes & `comp:cap` accuracy resolution to manifests/`orchestrator.rs`) |
| `DEC-009` | Owner Lexicon & `prices.json` `0.1.2` Consolidated Reader | `APPROVED` | Synced `prices.json` `0.1.2` across `lexicon/` & active `real-estate/1.2.0` |
| `DEC-010` | `listing.read` Non-Routable Direct Capability + Abstain | `REJECTED` (auto) / `APPROVED` (direct) | Aligned (`abstain: true` returned on upstream failure; unrouted) |
| `DEC-011` | TerraFlow Edition + Token Gateway (`gateway.mjs`) | `APPROVED` | Aligned (pre-auth 429, trusted proxy IP, `-Zip` excludes `data/`, `edition="terraflow"`, `fallback=false`) |
| `DEC-012` (`TG-2`) | SQLite / C-Crates vs Pure-Rust Storage Engine | **`UNRESOLVED`** | Preserved zero C dependencies; pure-Rust `FileMemory` hardened (`TG-2` open for user choice) |
| `DEC-013` | Hybrid 3-Tier Memory (Shared / Domain / Eval) | **`PROPOSED`** | Infrastructure & isolation implemented on pure-Rust `FileMemory` (`7` memory tests + ACL tests pass) |
| `DEC-014` (`TG-3`) | `desktop`/`exec` `"tool"` vs `"expert"` Taxonomy | **`UNRESOLVED`** | Strict approvals/allowlists enforced; manifest `"kind": "expert"` held for `TG-3` approval |
| `DEC-015` (`TG-1`) | Branch Reconciliation (`actions.rs`, `shell.script`, `2.7.0`, `aurioun.json`) | **`UNRESOLVED`** | Pre-alignment snapshots & `wt-area` patch preserved in scratch; `TG-1` held cleanly for user approval |
| `DEC-016` (`TG-5`) | Classifier `2.1.1` vs `2.0.0`, Encoder Swap, Retraining | **`UNRESOLVED`** | Active `2.1.1` & existing weights preserved; feedback pipeline aligned (`learn_from_feedback.py`) |
| `DEC-017` (`TG-4`) | Loopback HTTP API Mandatory Auth vs Opt-In | **`PROPOSED`** | Non-breaking loopback security fixes (`Host`/`Origin`/`/files/`/`config`/eval/headers) applied; breaking mandatory local auth held for `TG-4` |
