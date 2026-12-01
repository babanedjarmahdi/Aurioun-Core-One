# TASK-006 — Rent periods in the other spellings, as 2.13.0

**Issued:** 2026-12-01 · **Issued by:** the reviewer (CTO), from the 2.12.0 review
**Branch to work from:** `aurioun/tools-experts-lora`
**Agent branch:** `agent/task-006-rent-coverage` **in its own worktree** (see §7)
**Owner:** the session that authored 2.12.0 (`48bc8ed`)

---

## 1. Why

2.12.0 taught `per_month` the Latin scale words and the periods `par mois`,
`/mois`, `le mois`, `mensuel(le)?`, `par an`, `/an`, `l'année`, `par semaine`,
`per month`, `per year`, `monthly`, `yearly`. The review found forms still missing,
each of which leaves a **rent read as a sale price** — the exact corruption the fix
exists to prevent. 2.12.0 is immutable; this is 2.13.0.

## 2. Decision (do not reopen)

**Add only what is listed here.** Do not generalise the regex, do not touch the price
reader, do not change `strip_per_unit`'s replace-with-space behaviour (that behaviour
is what keeps a mixed sale+rent listing's sale price — see §5 A4).

## 3. Exact additions to `per_month` (`experts-src/listing-rules-native/src/lexicon.rs`)

Add these alternatives, nothing else:

| Language | Period | Rationale |
| --- | --- | --- |
| French | `chaque\s*mois` | "40 millions chaque mois" |
| French | `tous\s*les\s*mois` | "40 millions tous les mois" |
| French | `chaque\s*ann[ée]e` | yearly variant of the same |
| Arabic | `للسنة` | yearly |
| Arabic | `في\s*السنة` | yearly |
| Arabic | `سنوياً?` — must also match `سنويا` without the shadda | yearly |
| English | `per\s*week` | weekly |
| English | `a\s*month` | "$500 a month" |
| English | `each\s*month` | same shape |

**Case:** the Latin period alternatives must match case-insensitively so `L'année`
and `Par Mois` are caught. Scope the flag to the period group (e.g. `(?i:…)`) or to
the whole pattern if you can show Arabic is unaffected; say which you chose.

**Do not** add bare `mois`, bare `an`, bare `week`: without a preceding number and
period shape they would eat dates and other text.

## 4. Package 2.13.0

1. Copy `experts/listing-rules/2.12.0/` → `2.13.0/` **byte for byte**, then edit
   `component.json` **in place** with a text editor: only `version` and the
   `description` prefix change. **No `JSON.stringify`, no reindent** — the review
   already flagged 2.11.0→2.12.0 reindenting the whole file.
2. `model/places.json`, `model/prices.json`, `model/property-types.json` must keep
   the **same git blob hashes** as 2.12.0. Show the three `git rev-parse` values side
   by side.
3. `experts/listing-rules/ACTIVE` → `2.13.0`; `experts/listing-rules/HISTORY` gains
   `2.13.0` (it already lists 2.12.0).
4. Build the binary **from the tree that contains your source change** and install it
   into `2.13.0/bin/`, never into `2.11.0` or `2.12.0`. Prove it: the new binary must
   contain a marker absent from 2.12.0's (e.g. `grep -ac chaque` on both — your
   wording, your proof).
5. Do **not** rebuild or reinstall any other package version; do not commit `dist/`
   (it is git-ignored — AGENTS.md rule 6).

## 5. Acceptance

| # | Criterion | Proof |
| --- | --- | --- |
| A1 | Each new form reads no price | one test per row of §3, each failing if reverted |
| A2 | Sale prices unchanged | existing tests green; "Terrain 200m² prix 15 M DA" still 1500 |
| A3 | Case-insensitivity proven | test with `L'année` and `Par Mois` |
| A4 | Mixed listing keeps the sale price | test: "Terrain 2 milliards à vendre, location 40 millions par mois" → price 2000, not null |
| A5 | Package integrity | blob hashes of the three model files identical to 2.12.0 |
| A6 | No reindent | `diff` of `component.json` vs 2.12.0 shows only version + description |
| A7 | ACTIVE/HISTORY | file contents shown |
| A8 | Binary is 2.13.0's | marker grep on 2.12.0 vs 2.13.0 binaries |
| A9 | Suite | `CARGO_TARGET_DIR=<own> cargo test --release`; state the count and the target dir |

## 6. Out of scope

Editing 2.12.0 or any published package; the price reader; other languages; the
`per_hectare`/`per_meter_millions` patterns; the retention of rent *as a field*
(there is no rent field — this task only stops it being read as a sale price).

## 7. Working rules (no ambiguity)

- **Own worktree, own target dir.** The main checkout is shared with other sessions;
  `HEAD` has moved under the reviewer twice today. `git worktree add <outside the repo>
  --detach origin/aurioun/tools-experts-lora`, create your branch there, build there,
  and state the worktree path and `CARGO_TARGET_DIR` in the report.
- Never run `build.ps1` against the shared checkout while `ACTIVE` points elsewhere;
  it installs whatever `target/release` holds into the ACTIVE package.
- One commit for the source + tests, one for the package release — or a single commit
  if you prefer; say which and why. Report in AGENTS.md §6 format, including
  "Not tested".
