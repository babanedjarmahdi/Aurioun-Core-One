# ACO Release & Pre-Deployment Checklist

## A. Completed Verification Gates (`2026-11-29`)

- [x] **Workspace Build & Unit/Integration Tests:** `cargo test --release --workspace` passes (`233` passed, `0` failed, `1` ignored doc-test).
- [x] **JavaScript Tests:** `node --test tools/edition/gateway.test.mjs experts/listing-rules/1.0.0/test/rules.test.mjs experts/listing-rules/1.1.0/test/rules.test.mjs` passes (`21` passed, `0` failed).
- [x] **ACP v1 Conformance:** `acp_check.py` passes across all `15` active components (`ALL_15_ACP_PASS=True`).
- [x] **Core Domain Purge Check:** Production modules under `core/src/` free of domain vocabularies/rules (manifest-driven routing/planning).
- [x] **Immutable Rollbacks & Active Sync:** `build.ps1` updates only `ACTIVE` version folders (`IMMUTABLE_200=True`); active `exec`/`real-estate`/`tools` hashes match `target\release\`.
- [x] **Eval Regression Check:** `eval/run.py --suites retrieval,intents,routing` (`alignment-verify.json`) matches baseline `full-2026-11-24.json` (`0.000` delta).
- [x] **Edition Package Hygiene:** `dist/aurioun-terraflow.zip` (`43` entries) verified free of `data/`, `gateway-token`, and logs, with `edition="terraflow"` and `fallback=false`.

---

## B. Pre-Ship Pending Actions (Require User Confirmation / Field Run)

- [ ] **Resolve Governance Gates `TG-1..TG-5`:** Confirm handling of `main` `actions.rs`, `wt-area` `listing-rules 2.7.0`, `exec/1.0.0` `shell.script` manifest entry, default `config/aurioun.json` permissions (`TG-1`), C/SQLite policy (`TG-2`), `desktop`/`exec` kind taxonomy (`TG-3`), mandatory local HTTP auth (`TG-4`), and model retraining / classifier `2.1.1` vs `2.0.0` (`TG-5`).
- [ ] **Execute Physical Target Laptop Benchmarks:** Run `benchmarks/run-on-this-machine.ps1 -Label machine-a` and `-Label machine-b -Quick` on physical target CPUs (`i5 6th-gen` and `i3 2nd-gen 4 GB`) and adjust Machine B memory budgets accordingly.
- [ ] **Verify Non-Windows POSIX Targets (If Targeted):** Run `cargo test --workspace` on Linux/macOS to validate runtime behavior of `core/src/osproc.rs` process-group cleanup (`#[cfg(not(windows))]`).
