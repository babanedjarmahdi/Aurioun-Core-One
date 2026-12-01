# TASK-002 — From an append-only correction log to a verified promotion path

**Issued:** 2026-12-01 · **Branch to work from:** `aurioun/tools-experts-lora`
**Agent branch:** `agent/task-002-feedback-verification`
**Reviewer:** re-runs §5 on the agent's branch.

---

## 1. Why

`listing.feedback` records a person's correction of what the readers found and then
does nothing with it. In `experts-src/real-estate/src/main.rs` (≈133–199,
`feedback_with_grant`) each call appends to `<expert_data>/feedback.jsonl` (falling
back to `<data>/feedback.jsonl`), refuses a symlinked file, and returns
`{"recorded": n, "file": "feedback.jsonl", "side_effect": true}`. Nothing reads the
file: no queue, no verification, no effect on the rules or the lexicon.

The product claim is that rules improve from real corrections. Today that is a manual,
undocumented process at best.

## 2. Decision (do not reopen)

**Event-sourced, not mutable.** `feedback.jsonl` stays append-only and remains the
source of truth for *what a person said*. Verification is appended to the **same**
file as further events (`{"kind":"verified"|"rejected", "of":"<id>", ...}`) — never an
in-place rewrite, never a second file that can disagree with it.

**Nothing is promoted on a single person's word.** A correction becomes a rule only
through a versioned package release with a regression case, and the gate is a command
the reviewer can re-run.

## 3. Behaviour required

1. **Stable ids.** Every recorded correction gets an id (content hash is acceptable)
   and the response returns it. Re-recording the same correction is idempotent.
2. **Review queue.** A read-only listing of corrections whose latest state is
   `pending`, with the listing text, the field, the old value, the new value, and who
   said it. Exposed both on the CLI (`aurioun feedback queue --json`) and over the
   management API; no writes without the operator's approval flow.
3. **Verification.** `verify <id> --reason` and `reject <id> --reason` append events.
   Verifying requires either the operator (CLI/HTTP) or two independent verified
   confirmations of the same correction; a component can never verify its own output.
4. **Promotion.** `aurioun feedback promote --since <date>` produces a **new** rules or
   lexicon package version (never an in-place edit), containing only verified
   corrections, plus a generated regression case per promoted correction under the
   package's tests. The command prints the version bump and the files it wrote.
5. **Audit.** Every verify/reject/promote writes an audit record and names the actor.
6. **Robustness.** Missing file → empty queue (no error). Malformed line → skipped with
   a count, never a crash. The file remains symlink-refused.

## 4. Out of scope

Automatic training of the language model; the CRM's own correction tables (they stay
authoritative for property data — this task is about *reader* corrections); UI.

## 5. Acceptance (each maps to a command)

| # | Criterion | Proof |
| --- | --- | --- |
| A1 | ids returned; idempotent re-record | `feedback` call twice → one event |
| A2 | queue lists pending with the five fields | CLI/HTTP output shown |
| A3 | a component cannot verify itself | test: verify from a component → refused |
| A4 | rejected never promoted | run `promote` after a reject → absent from the package |
| A5 | promote writes a new package version + regression case | command output + `git diff` of the new version dir |
| A6 | the promoted case fails against the old package | run the new test against the previous version, show red |
| A7 | old logs still read | fixture `feedback.jsonl` from 1.2.0 loads |
| A8 | `CARGO_TARGET_DIR=target-sec cargo test --release` green | exact count (baseline 270/270) |

## 6. Risks to state

- Id collisions if the id is a content hash of a normalized payload.
- A promotion that changes existing behaviour: the regression corpus must pair each
  promoted case with at least one unchanged case that used to pass.
- Size: the log grows forever; state the expected growth per 1 000 corrections.
