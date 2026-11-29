# ACO Edition & Deployment Specification

**Edition Manifest:** [`editions/terraflow/edition.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/editions/terraflow/edition.json)  
**Build & Packager Scripts:** [`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/build.ps1), [`tools/edition/build-edition.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/build-edition.ps1), [`tools/edition/gateway.mjs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/gateway.mjs)

---

## 1. Edition Isolation Architecture

An ACO Edition selects a strict subset of Experts and configuration over the single unchanged `aurioun.exe` Core binary:

1. **Identity & Config Validation (`core/src/config.rs`):** `Config::edition` defaults to `"universal"`, accepts `[a-zA-Z0-9_-]{1,64}` (rejecting traversal patterns such as `"../escape"` with `BAD_REQUEST`), and surfaces in `GET /v1/status` (`"edition"`).
2. **Storage & Capability Boundaries (`core/src/engine.rs`):**
   - Non-default editions isolate shared memory at `<data_dir>/editions/<edition>/memory.jsonl` (`FileMemory::for_edition`) AND enforce logical `edition` filtering inside every `MemoryFilter` query.
   - Components excluded from an edition's `experts/` tree return `UNKNOWN_CAPABILITY` cleanly (`core/tests/edition.rs`).
3. **Immutable Builds (`build.ps1`):** Copies fresh `target/release/*.exe` only into each component's `ACTIVE` version folder (opt-in `-AllVersions` required to touch non-active folders), preserving historical rollback binaries identically.

---

## 2. TerraFlow Edition Profile (`editions/terraflow/edition.json`)

- **Included Components (`8`):** `listing-rules@2.6.0`, `listing-classifier@2.1.1`, `text-encoder@1.1.0`, `real-estate@1.2.0`, `units@1.0.0`, `reason@1.0.0`, `tools@1.0.0`, `llm-local@1.0.0`.
- **Excluded Components (`7`):** `db`, `desktop`, `exec`, `fs`, `web`, `telegram-pc`, `commerce`.
- **Offline LLM Safety (`language_model`):** Explicit `edition: "terraflow"` and `language_model: { "model": "auto", "fallback": false }` prevent unverified fallback hallucinations in CRM responses while still permitting offline GGUF models placed under `<dist>/data/models/` despite `net.enabled: false`.
- **Redistributable Gateway & Packaging:** [`gateway.mjs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/gateway.mjs) exposes only allowlisted gateway capabilities (`listing.extract`, `listing.classify`, `listing.feedback`, `text.embed`) over bearer token; `build-edition.ps1 -Edition terraflow -Zip` preserves local `dist/editions/terraflow/data/` on disk while **excluding `data/`** (`gateway-token`, logs, memory, feedback) from `dist/aurioun-terraflow.zip` (`43` entries, `0` secret leaks verified).
