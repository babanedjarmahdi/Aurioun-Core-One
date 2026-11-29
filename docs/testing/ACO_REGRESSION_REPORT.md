# ACO Regression Report (Phase 6)

**Comparison Baseline:** [`eval/results/full-2026-11-24.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/eval/results/full-2026-11-24.json) & Baseline System Tests (`158` Cargo tests pre-alignment)  
**Post-Alignment Verification:** [`eval/results/alignment-verify.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/eval/results/alignment-verify.json) & Full Post-Edit Runs (`2026-11-29`)

---

## 1. Functional & Evaluation Accuracy Parity (`eval/run.py`)

Removing all domain regexes, units, listing starters, stopwords, `looking_for`/`non_specifie` sentinels, and domain prompts from `core/src/` into component manifests produced **zero accuracy regression** across all executed Core understanding, routing, and embedding retrieval suites:

| Suite / Dataset | Metric | Baseline (`full-2026-11-24.json`) | Post-Alignment (`alignment-verify.json`) | Delta |
|---|---|---|---|---|
| `retrieval` (`text-encoder@1.1.0`, `n=36`) | Recall@1 | `0.333` | `0.333` | **`0.000`** |
| `retrieval` (`text-encoder@1.1.0`, `n=36`) | Recall@5 | `0.764` | `0.764` | **`0.000`** |
| `retrieval` (`text-encoder@1.1.0`, `n=36`) | Recall@10 | `0.847` | `0.847` | **`0.000`** |
| `retrieval` (`text-encoder@1.1.0`, `n=36`) | MRR | `0.510` | `0.510` | **`0.000`** |
| `retrieval` (`text-encoder@1.1.0`, `n=36`) | nDCG@10 | `0.579` | `0.579` | **`0.000`** |
| `intents` (`intent_test_handwritten.jsonl`) | Accuracy | `0.893` (`15/20 ar, 18/18 en, 17/18 fr`) | `0.893` (`15/20 ar, 18/18 en, 17/18 fr`) | **`0.000`** |
| `intents` (`intent_test2_frozen.jsonl`) | Accuracy | `0.950` (`19/20 ar, 9/10 en, 10/10 fr`) | `0.950` (`19/20 ar, 9/10 en, 10/10 fr`) | **`0.000`** |
| `intents` (`intent_test3_questions.jsonl`) | Accuracy | `0.848` (`9/11 ar, 10/11 en, 9/11 fr`) | `0.848` (`9/11 ar, 10/11 en, 9/11 fr`) | **`0.000`** |
| `routing` (`n=22`) | Accuracy | `0.955` (`21/22`) | `0.955` (`21/22`) | **`0.000`** |

*(Suites `quantities` and `orders`, which specifically benchmark local LLM extraction rather than Core understanding/routing, were not part of the `retrieval,intents,routing` regression check.)*

---

## 2. Backward-Compatibility & Contract Preservation

1. **Historical Rollback Binaries (`experts/*/2.0.0`):** Verified via pre/post SHA-256 checksum comparison across `build.ps1` runs (`IMMUTABLE_200=True`); older versions are untouched while active `1.0.0`/`1.2.0`/`2.6.0` binaries are synchronized.
2. **Legacy `data/memory.jsonl` Compatibility:** Records missing `tier`, `edition`, `user_id`, or `session_id` cleanly default to `tier="shared"` and `edition="universal"`.
3. **MCP Tool Surface (`tests/mcp.rs`):** Fixed broken stale `2.0.0` path guard that previously masked skipped real-expert MCP tests; both `handshake_list_and_call` and `real_experts_are_exposed_as_tools` now run and pass against active `2.1.1` and `2.6.0` binaries.
4. **Orchestration Precision (`orchestrator.rs`, `engine.rs`):** Eliminated `<component>` key collision (`comp:cap`), null `{label: null}` confidence suppression, fallback `"error"` misclassification (`uncertain` preserved), and prefix-corrupted `Derived` substitution (`price` vs `price_per_m2`).
5. **Known Remaining Deltas Requiring Gate `TG-1..TG-5`:** See [`ACO_FINAL_ENGINEERING_REPORT.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/final/ACO_FINAL_ENGINEERING_REPORT.md) for intentional non-changes (`listing-rules 2.7.0`, `exec/1.0.0` `shell.script` manifest entry, loopback unauthenticated default, no model retraining).
