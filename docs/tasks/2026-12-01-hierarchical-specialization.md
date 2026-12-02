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

1. **Two layouts, both defined.** *Source:* `lexicon/regions/<code>/` holding
   `region.json` (`code`, `name`, `version`, `parent`, `languages`),
   `property-types.json` and `prices.json`; the Algeria content moves there as `dz`
   v1 **byte-identical** (same git blob hashes, shown in the report), and
   `lexicon/real-estate/` keeps working as a shim for one release.
   *Package:* the expert reads only its own `model/` directory — today
   `experts-src/listing-rules-native/src/main.rs` reads `places.json`,
   `property-types.json` and `prices.json` flat from `model_dir`. A release therefore
   copies the pack to `model/regions/<code>/`, and the loader resolves
   `model/regions/<code>/` → flat `model/` (one-release fallback) → built-in defaults.
   A test must prove an old package with a flat `model/` still loads.
2. **Overlays.** `data/overlays/<workspace>/` with the same schema, restricted to
   additive keys (aliases, place names, price notes). An overlay can add and refine,
   never redefine a shared rule; a conflicting key is refused at load with the key name.
3. **Resolution — the expert owns it.** The expert resolves the chain, because it owns
   the lexicon. The Core writes `region` (default `"dz"`) and `overlay` (default none)
   into the model state it already hands the expert (`data/models/active.json`, written
   by `sync()` in `core/src/models.rs`) — no new channel, no new side file.
   Deterministic order: base → region → overlay; the resolved chain is reported in the
   response metadata (`packs: ["base@1", "dz@1", "ws_x@3"]`).
4. **Second country — `fr`, minimal.** Ship `lexicon/regions/fr` (France) as the proof pack:
   a handful of property types (`maison`, `appartement`, `terrain`), the same generic
   price expressions the parser already reads, **no** Darija notes, no parser changes.
   Show the same listing read under `dz` and `fr` with different, explainable output.
   Do not add a second language's colloquial layer; that is a future pack, not this one.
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
