# ACO — Independent Re-Verification of the Mission Numbers

**Verified commit:** `5c0bcd3` — *feat(core): dependency-aware registry, provider ordering, interruptible tool unload*
**Date:** `2026-11-29`, from `11:05` to `11:25` (local)
**Reviewer:** independent session (not the implementation agent)
**Purpose:** re-produce every number in `ACO_TEST_RESULTS.md` and `ACO_FINAL_ENGINEERING_REPORT.md` against the committed tree, and record where the reported numbers depend on state that is not in git.

## Method

The committed tree was checked out in a **detached worktree** (`.aco-verify/wt-5c0bcd3`), so no working-tree change, no branch, and no untracked file from the implementation session could influence a result. Same host as the original report:

| Item | Value |
|---|---|
| OS | Windows 11 Pro 10.0.26300 |
| Rust | `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `stable-x86_64-pc-windows-gnu` |
| Node | `v24.19.0` |
| Python | `3.11.16` from `.venv-experts` |
| Hardware | 12 logical CPUs, 16 237 MB RAM |

## Results

| Gate | Reported | Reproduced | Verdict |
|---|---|---|---|
| `build.ps1` → `cargo test --release --workspace` | `233` passed, `0` failed, `1` ignored | **`233` passed, `0` failed, `1` ignored** (39 targets) | ✅ exact |
| Breakdown: `aurioun-core` lib / `tests/supervisor.rs` / `tests/mcp.rs` / `tests/edition.rs` | `79` / `26` / `2` / `2` | **`79` / `26` / `2` / `2`** | ✅ exact |
| Breakdown: `acp` 6, `aurioun-kernels` 11, `listing-rules-native` 22, `tools-native` 9, `units-native` 5, `commerce` 7 | as reported | **all match** | ✅ |
| `node --test` (gateway + `listing-rules/1.0.0` + `1.1.0`) | `21` (8+6+7) | **`21` (8+6+7)** | ✅ exact |
| `acp_check.py` on all active components | `15/15` | **`14/15`** | ⚠️ see F3 |
| `aurioun diagnose` | `13/15` healthy (`db`, `telegram-pc` unconfigured) | **`12/15`** healthy (`db`, `telegram-pc`, `llm-local`) | ⚠️ see F3 |
| `eval/run.py` zero delta, `system_bench.py` timings | `0.000` delta; boot `68.5 ms`, idle `9.3 MB`, p50 `2.995 ms` | **not re-run** | ◻️ requires `data/` and the private corpora (gitignored); the reported figures remain unverified independently |

## Findings

**F1 — the suite is not green from a clean checkout (medium).**
`cargo test --workspace` on the worktree runs **231 passed, 1 failed, 1 ignored**. The failure is
`mcp::real_experts_are_exposed_as_tools`, which panics with
`expected active native classifier at .../experts/listing-classifier/2.1.1/bin/listing-classifier.exe`.
`experts/*/*/bin/` is gitignored and only `build.ps1` installs it, so the suite is green *only after the build step*.
The command in the report says "via build.ps1", which is accurate, but a fresh clone cannot run `cargo test` at all:
the test should either be skipped with an explicit reason or the prerequisite should be part of the documented command.

**F2 — one test was flaky and is now deterministic (medium).**
`tests/supervisor.rs::simultaneous_cold_starts_cannot_overshoot_the_budget` depended on host free RAM through
`min_free_ram_mb` (256 MB by default). It failed twice on this host while another ACO instance was running:
`RESOURCE_EXHAUSTED: starting 'left' needs 40.0 MB; only 243.7 MB RAM free (min_free_ram_mb 256.0 MB)`, and passed
once the memory was released. Fixed by neutralising the floor in the `Sandbox::engine` helper
(`cfg.min_free_ram_mb = 0.0`); the test that exercises the floor (`min_free_ram_mb = 999_999_999.0`) sets it itself
and is unaffected. After the fix the file passed **26/26** three times in a row.

**F3 — two reported gates depend on assets that are not in git (low, but must be stated).**
`acp_check.py` reaches `15/15` and `diagnose` reaches `13/15` only with the model files present:

- `experts/text-encoder/1.1.0/model/weights.bin` (122 MB, gitignored) — in the clean worktree the component answers
  `NOT_READY: weights: The system cannot find the file specified`; copying the file in makes `acp_check.py` pass.
- `llm-local` needs its base model from `models-src/` (gitignored) — without it `load` fails and `diagnose` reports it unhealthy.

The report should name this prerequisite; as written, `15/15` and `13/15` read as properties of the commit.

## Commands

```bash
git worktree add .aco-verify/wt-5c0bcd3 5c0bcd3
cd .aco-verify/wt-5c0bcd3

# Rust, exactly as the report ran it (build + install bins + release tests)
powershell -NoProfile -ExecutionPolicy Bypass -File build.ps1

# Rust, plain (no build step): 231 passed, 1 failed
cargo test --workspace --no-fail-fast

# Node
node --test tools/edition/gateway.test.mjs
node --test experts/listing-rules/1.0.0/test/rules.test.mjs
node --test experts/listing-rules/1.1.0/test/rules.test.mjs

# ACP conformance, per active component
for d in experts/*/; do v=$(cat "$d/ACTIVE" 2>/dev/null | tr -d '\r\n'); \
  [ -n "$v" ] && "$PY" tools/conformance/acp_check.py "$d$v"; done

# Health
./target/release/aurioun.exe diagnose
```

## Conclusion

The numbers in `ACO_TEST_RESULTS.md` are **truthful for the state they describe** (the build-installed release tree),
and the per-crate breakdown reproduces exactly. They are **not** properties of a clean checkout: one integration test
requires installed binaries, and two gates require model weight files outside git. The report should state those
prerequisites, and the flakiness in F2 is fixed in the tree that follows this document.
