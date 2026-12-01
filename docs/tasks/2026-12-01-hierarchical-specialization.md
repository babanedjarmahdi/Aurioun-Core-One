# TASK-007 — Hierarchical specialization: country and agency are data, not models

**Issued:** 2026-12-01 · **Branch to work from:** `aurioun/tools-experts-lora`
**Agent branch:** `agent/task-007-region-packs`
**Reviewer:** re-runs §5 on the agent's branch.

---

## 1. Why

Today the pyramid stops at level 2: Algeria only. The lexicon (`lexicon/real-estate`),
the rules (`experts-src/listing-rules-native`) and the colloquial notes are one
undifferentiated bundle, and the Core loads one lexicon for every request
(`docs/audit/IMPLEMENTATION_REPORT_2026-12-01.md` §B.3). There is no way to add a second
country without editing the shipped package, and no way to keep an agency's private
conventions (level 4) separate from the shared knowledge (level 2).

## 2. Decision (do not reopen)

**Specialization is knowledge, not weights.** A country is a **region pack**: a
versioned directory with its own lexicon, rules parameters, gazetteer, price catalog
and colloquial notes. An agency is an **overlay pack**: the same schema, scoped to one
workspace, applied above the country pack. No per-country model, no fine-tune per
agency.

**Packs are additive and explicit.** The Core never infers a country from the text to
*choose different rules silently*; it resolves a pack chain from configuration
(`region = "dz"` default), and the answer names the pack versions that produced it.

## 3. Behaviour required

1. **Pack layout.** `lexicon/regions/<code>/` with `region.json` (`code`, `name`,
   `version`, `parent`, `languages`), and the existing Algeria content moved there as
   `dz` v1 **without behaviour change**. The old path keeps working (a shim or a
   materialised copy) for one release.
2. **Overlays.** `data/overlays/<workspace>/` with the same schema, restricted to
   additive keys (aliases, place names, price notes). An overlay can add and refine,
   never redefine a shared rule; a conflicting key is refused at load with the key name.
3. **Resolution.** Deterministic order: base → region → overlay; the resolved chain is
   reported in the response metadata (`packs: ["base@1", "dz@1", "ws_x@3"]`).
4. **Second country.** Ship one non-Algeria pack as proof (minimal: types, generic price
   expressions, no colloquial notes) and show the same listing read under both packs
   with different, explainable output.
5. **Tests.** A pack can be added, removed and upgraded without touching Rust code;
   removing a pack falls back to base with a stated reason.

## 4. Out of scope

Translation of UI; models per region; downloading region packs (that is TASK-003);
CRM workspace wiring beyond the overlay directory name.

## 5. Acceptance

| # | Criterion | Proof |
| --- | --- | --- |
| A1 | Algeria content moved, outputs identical | RE-Gold 83/83 before and after |
| A2 | chain reported in metadata | response excerpt |
| A3 | overlay conflict refused with key name | test |
| A4 | second country changes output explainably | same listing under `dz` and the new pack |
| A5 | upgrade/remove without code change | test or command transcript |
| A6 | tests | `CARGO_TARGET_DIR=target-sec cargo test --release`, exact count |

## 6. Risks to state

- Package-version compatibility with published editions (AGENTS.md §1.5).
- Price parsing is the riskiest shared rule; a region pack must not fork the parser,
  only its data and its parameters. State how the second country's prices are read.
