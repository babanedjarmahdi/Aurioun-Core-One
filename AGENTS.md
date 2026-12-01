# AGENTS.md — rules for any coding agent working in this repository

This file is the contract between the implementing agent (e.g. Antigravity) and the
reviewer. Read it fully before the first edit. It is not advice; the reviewer checks
each numbered rule against the diff and the commands' output.

## 0. What this repository is

Aurioun Core One (ACO) is a local-first Rust "Core" that routes a user's request to
Experts over ACP, then verifies and reconciles their answers. It ships as a library,
a CLI (`aurioun`), an HTTP/MCP server, and an edition (`editions/terraflow`) embedded
in the TerraFlow CRM desktop app.

The sibling repository `../TerraFlow-CRM` (Node/TS API + Vite web + Electron desktop)
consumes ACO. Work there follows its own `AGENTS.md`; do not mix the two in one branch.

## 1. Non-negotiable engineering rules

1. **Evidence over claims.** Every statement in your report ("tests pass", "faster",
   "sha verified") must name the command you ran and paste its decisive lines.
   A claim without output is treated as false. This rule exists because a previous
   report declared a gate green while `tsc` was red at HEAD.
2. **Deterministic first.** Rules (Rust, in `experts-src/listing-rules-native`) decide;
   the language model is a second reader, never the authority. Never move a decision
   from rules to the model.
3. **No runtime network.** The product runs offline. Network is allowed only at
   explicit install/pull time (`aurioun models pull`), always against a pinned URL
   and a catalog SHA-256.
4. **Nothing unverified enters `data/`.** Downloads are verified byte-exact against
   the catalog before use; a mismatch deletes the file and returns an error.
5. **Backward compatibility of catalogs and state.** Existing `config/models.json`
   files, `data/models/active.json` files, and published editions must keep working;
   new fields are additive and optional. If you change a schema, add a migration or
   a reader that tolerates the old shape, and test it.
6. **Editions are generated, not committed.** `dist/` is git-ignored: an edition is
   rebuilt locally from `config/` and `experts/` when publishing, and no edition file
   belongs in a commit. Never hand-edit an edition copy; change the source and rebuild.
7. **No secrets, no absolute paths in tracked files.** Machine-local paths belong in
   `data/` (git-ignored) or state files, never in `config/` or source.
8. **Fail closed and loudly.** A component that cannot start must answer `NOT_READY`
   with the remedy (`run: aurioun models pull …`), not silently degrade.
9. **Do not weaken tests to make a gate pass.** If an existing test contradicts your
   change, stop and report; the reviewer decides.
10. **Small commits, one idea each.** A commit message says what changed and why, not
    "fixes".

## 2. Do not touch (reviewer rejects the diff)

- `experts/approvers/**` policies: the empty approver list is a security invariant
  (process stays `pending`; only the operator approves). There is a test that must
  keep passing: `an_empty_approver_list_…` in `core/tests/supervisor.rs`.
- Permission surface in `config/aurioun.json`: `fs_read`/`fs_write` stay inside
  `data/files`; `net.hosts` stays as-is unless the task is explicitly about it.
- `core/src/sha256.rs` verification logic and the catalog's pinned hashes, unless the
  task is explicitly about a catalog artifact.
- Any file under `docs/audit/` (historical evidence; add a new file instead).
- `lexicon/real-estate/*.json` versions already published to an edition: publish a
  new version, never edit in place.

## 3. Environment (Windows, bash shell)

| Purpose | Command |
| --- | --- |
| Build + install experts | `powershell -ExecutionPolicy Bypass -File build.ps1` |
| Rust tests (isolated target dir; the running server locks `target/`) | `CARGO_TARGET_DIR=target-sec cargo test --release` |
| One crate's tests | `CARGO_TARGET_DIR=target-sec cargo test --release -p <crate>` |
| Rules package tests | `cd experts-src/listing-rules-native && CARGO_TARGET_DIR=../../target-sec cargo test --release` |
| Python measurement | `D:/aurioun-train/venv/Scripts/python.exe -I path/to/script.py` |

Shell rules learned the hard way:
- `curl` with Arabic/quoted Unicode on this shell mangles the text. Use Python or Node
  for any request carrying non-ASCII.
- Run Python measuring or fixture scripts with `-I` so no stray `json.py` in the cwd
  can shadow imports.
- `target/release/aurioun.exe` is often locked by a running `aurioun serve`. Never kill
  it silently; use a separate `CARGO_TARGET_DIR` or ask.

## 4. Working protocol

1. Read the task file under `docs/tasks/` (e.g. `docs/tasks/2026-12-01-gpu-cuda.md`).
   If none exists for your work, stop and ask for one.
2. Branch: `agent/<task-id>-<short-slug>` from the branch named in the task.
3. Implement, then run the task's **verification commands** yourself.
4. Commit(s) on that branch. Message format: `type(scope): imperative summary` +
   a body with *what/why/evidence* (command + decisive output lines).
5. Report back in the task's reporting format (§ in the task file). Include:
   files changed, commands run with results, measurements with units, what you did
   **not** test, and open risks.
6. Do not merge to `master`/`main` and do not push to a release branch. The reviewer
   merges after reading the diff and re-running the gates.

## 5. Definition of done (all must hold)

- [ ] The task's acceptance criteria are each mapped to an executed command + output.
- [ ] `CARGO_TARGET_DIR=target-sec cargo test --release` passes; the count is stated.
- [ ] New behaviour has a test that fails when the behaviour is reverted.
- [ ] Backward compatibility shown: an old `active.json` / old catalog still loads
      (state the test or the command that proves it).
- [ ] Docs updated in the same branch: `docs/LANGUAGE_MODELS.md` / `docs/DEPENDENCIES.md`
      when a dependency, artifact, or runtime parameter changes.
- [ ] Edition rebuilt and smoke-checked if `config/` or `experts/` changed (it is
      not committed; `dist/` is ignored).
- [ ] Rollback path stated in one paragraph.
- [ ] No secret, no machine path, no disabled test in the diff.

## 6. Reporting template

```
Task: <id>            Branch: <branch>            Commits: <sha list>
Changed: <file — one line each>
Verified:
  $ <command>
  <decisive output lines>
Measured: <metric = value (unit), before → after, method>
Not tested: <honest list>
Risks / follow-ups: <list>
```

## 7. Escalate instead of guessing

Stop and report (do not improvise) when:
- a pinned artifact (URL or SHA-256) does not exist or does not match;
- the change requires touching the do-not-touch list;
- a test failure looks unrelated to your change (say so with the full output);
- the task's acceptance criteria cannot be met on this machine (state the hardware
  fact, e.g. "no nvcc/cmake/MSVC installed").
