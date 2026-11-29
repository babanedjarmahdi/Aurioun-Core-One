# ACO Hybrid 3-Tier Memory Architecture

**Implementation Modules:** [`core/src/memory.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/memory.rs), [`core/src/engine.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/engine.rs), [`core/src/permissions.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/permissions.rs), [`experts-src/real-estate/src/main.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/experts-src/real-estate/src/main.rs)

---

## 1. Three Logical Tiers & Storage Separation

| Tier | Scope Name | Ownership & Access Policy | Persistence Layout |
|---|---|---|---|
| **Tier A: Shared Context** | `tier: "shared"` | Managed by Core (`FileMemory` + `MemoryFilter`). Requires user/session/edition match (`edition`, `tenant_id`, `user_id`, `session_id`). Non-approver components cannot write `shared` notes via `core.remember`. | `data/memory.jsonl` (`universal`) or `data/editions/<edition>/memory.jsonl` |
| **Tier B: Expert Domain** | `tier: "domain"` + `<expert_data>` | Owned per component (`domain`, `component`). Cross-component Tier B recall (`component != caller`) is denied and audited (`core.recall.denied`). Unprivileged experts get isolated `expert_data` (`data/experts/<id>/`). | Scoped JSONL records in Core index + isolated `data/experts/<id>/` (e.g., `real-estate/feedback.jsonl`) |
| **Tier C: Evaluation & Learning** | `tier: "eval"` | System/offline only. Components are blocked from reading/writing `eval` records (`core.remember.denied`, `core.recall.denied`). Offline datasets & learning scripts live under `eval/` and `training/`. | `eval/results/`, `training/data/feedback/` (`training/learn_from_feedback.py`) |

---

## 2. Crash-Safety, Relevance Integrity & Governance (`FileMemory`)

- **UTF-8 Torn-Tail & Newline Repair:** Reads with `read_until(b'\n')` + `String::from_utf8_lossy` so incomplete multi-byte writes at EOF never corrupt prior notes; `open_append_newline_safe()` inspects trailing bytes and appends `\n` if missing before writing.
- **Cross-Process Consistency & Compaction:** Tracks `(file_len, mtime)` (`stamp`) and reloads automatically on external modification so separate CLI/`serve` processes never collide on IDs. Supports `delete` (tombstone), `update`, normalized-text+scope deduplication, rounded vector serialization, and atomic `compact()` (creating `.jsonl.bak` + `.jsonl.tmp` with `sync_all()`).
- **Pre-Filter Scoring:** `Index::search_filtered` restricts active indices using `MemoryFilter::matches` **before** computing BM25 IDF/average lengths and semantic `best_cos` / `MEANING_MARGIN`, preventing private user/session/edition/domain notes from either leaking or skewing ranking scores.
- **Future SQLite Gate (`TG-2` / `DEC-012`):** Zero C crates are added (`FileMemory` pure-Rust index remains canonical until MSVC/GCC toolchain policy is explicitly approved).
