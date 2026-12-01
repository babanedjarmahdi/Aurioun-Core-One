# TASK-003 — Device sync: knowledge only, opt-in, verifiable

**Issued:** 2026-12-01 · **Branch to work from:** `aurioun/tools-experts-lora`
**Agent branch:** `agent/task-003-device-sync`
**Reviewer:** re-runs §5 on the agent's branch.

---

## 1. Why

There is no sync at all (`docs/audit/IMPLEMENTATION_REPORT_2026-12-01.md` §B.4), and
that absence is currently what protects the user: nothing leaves the machine. The
product needs the *knowledge* to reach a second device (desktop + phone) without
turning that into a copy of the customer's data in someone else's storage.

## 2. Decision (do not reopen)

**Sync knowledge, never user data.** What may sync is exactly what is already
publishable and versioned:

- edition manifests (`editions/*/edition.json`),
- rules and lexicon packages (versioned directories),
- the model catalog (`config/models.json`) — metadata only, never model weights here,
- optionally the feedback **counts**, never the feedback text.

What never syncs: properties, clients, corrections, portions, phone numbers, seller
names, messages, photos, conversations, `data/files/**`, `data/models/active.json`.

**Immutable versions, no merge.** A package version is never edited in place. A device
converges to the highest version it is offered; a lower or equal version is a no-op.
There is no three-way merge and therefore no sync conflict to resolve.

**Pull, not push. Off by default. Per device.** Each device opts in by configuration
after seeing the manifest. No telemetry, no device registry, no accounts created by
this task.

## 3. Behaviour required

1. `aurioun sync plan --from <url>` — fetch the manifest, verify every artifact
   version against the SHA-256 the manifest declares (all artifacts are checked in
   `pull`; `plan` may check the manifest's own shape and versions only, and must say
   so in its output), and print exactly what would be installed, upgraded or skipped,
   with byte sizes. No writes.
   **Trust model (decided, do not invent a signature):** the manifest is trusted
   because the operator named its URL in configuration. Phase 1 has **no signature**;
   SHA-256 pins integrity, not authorship. `sync plan --show-policy` must say that in
   plain words, in Arabic and English, so nobody believes a mirror cannot lie.
2. `aurioun sync pull --from <url>` — install atomically: download to a temp dir,
   verify every artifact's SHA-256 against the manifest, then swap directories; on any
   failure the previous version stays active and the temp dir is removed.
3. **No downgrade.** A manifest offering a lower version than installed is refused,
   and the refusal is stated. An equal version is a no-op.
4. **Audit.** Each plan/pull writes an audit record: url, manifest hash, package
   versions, bytes, outcome, actor.
5. **Privacy manifest.** The manifest schema has no field capable of carrying free
   text from the user's data; the reviewer checks the schema, not just the code.
   A `--show-policy` command prints, in Arabic and English, what leaves the device.
6. Offline default: without a configured source, every sync command answers
   `NOT_READY` with the remedy — it must never attempt an implicit network call.
7. The host in `--from <url>` must be allowed by the net grant (TASK-004 semantics).

## 4. Out of scope

User-data sync (that is a CRM decision, with its own privacy review); accounts,
identity, device registration; background/automatic sync; mobile client code.

## 5. Acceptance

| # | Criterion | Proof |
| --- | --- | --- |
| A1 | `sync plan` writes nothing | compare tree hash before/after |
| A2 | tampered artifact refused, old version intact | flip a byte in the mirror → pull fails, active version unchanged |
| A3 | downgrade refused with the versions named | manifest v+1 then v → message shown |
| A4 | equal version is a no-op | second pull: "up to date", zero downloads |
| A5 | manifest schema cannot carry user text | schema diff shown + test that unknown fields are rejected |
| A6 | no network without a configured source | strace/log or test assertion |
| A7 | tests | `CARGO_TARGET_DIR=target-sec cargo test --release`, exact count |

## 6. Risks to state

- Manifest authenticity: phase 1 trusts the operator-configured URL and pins
  integrity only; a signature is deliberately out of scope. The policy text must say
  this, and the report must say what remains open.
- Disk: an update needs space for old + new package; state the requirement.
- The Arabic policy text is user-facing: it must be reviewed for accuracy, not written
  as marketing.
