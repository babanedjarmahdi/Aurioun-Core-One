# ACO Component Contract Specification (ACP v1)

**Wire Specification:** [`spec/PROTOCOL.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/spec/PROTOCOL.md)  
**Manifest Schema:** [`spec/component.schema.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/spec/component.schema.json)

---

## 1. ACP v1 Wire Protocol & Error Discipline

Every component communicates over line-delimited UTF-8 JSON on `stdin`/`stdout` (`stderr` reserved for unparsed logs;Core tolerates stray non-JSON output lines):

1. **Startup Handshake (`hello`):** Must answer within `health.startup_timeout_ms` with matching `component`, `version`, `capabilities`, and `protocol: 1` (Supervisor rejects any `protocol != 1` as `INCOMPATIBLE`). Must NOT load heavy weights/models during `hello`.
2. **Health (`health`):** Reports `loaded: bool` and optional `rss_mb`. Must remain `loaded: false` after `hello`, `unknown op`, malformed JSON, non-object JSON, and `UNKNOWN_CAPABILITY`.
3. **Load / Unload (`load`, `unload`, `shutdown`):**
   - `load` initializes weights/watchers idempotently and reports measured `load_ms` (`experts-src/acp/src/lib.rs`, `tools-native`).
   - `unload` cancels background threads cleanly (`fs`, `web`, `db`, `telegram-pc`) and releases heavy buffers (`llm-local`, `text-encoder`, `listing-classifier`), transitioning to `started_idle` while remaining cleanly reloadable.
   - `shutdown` flushes state, stops background threads, and exits with code `0`.
4. **Invocation (`invoke`):** Shared SDK (`acp::serve_io`) rejects non-object JSON with `BAD_REQUEST` and unknown capabilities with `UNKNOWN_CAPABILITY` **before** calling `load()`. Inputs and outputs are validated by Core (`schema.rs`) against `input_schema` and `output_schema`.
5. **Bidirectional `call` & `event` Envelopes:**
   - Components may request capabilities (`{"call": N, "capability": "...", "input": {...}}`). Core enforces `MAX_CALL_DEPTH = 3`, stack cycle detection (`A -> B -> A` rejected with `BAD_REQUEST`), Core capability ACLs, and maps Core errors back to ACP error codes in `acp::Core::call`.
   - Components may emit `{"event": {"type": "...", "data": {...}}}` parsed structurally via `serde_json` (`invoke.request` attributes `from = Some(source_component)` and denies `core.*` calls).

---

## 2. Manifest Contract & Dependencies

- **Manifest Extensions (`manifest.rs` + `component.schema.json`):** Supports capability `routing` metadata (`statement_only`, `quantity_units`, `quantity_prefixes`, `record_patterns`, `follow_phrases`, `non_starter_compounds`, `fields_pointer`, `empty_markers`, `exclusive`, `fallback`, `intents`) and `accuracy` maps (`measured_on`, `fields`), eliminating hardcoded domain logic from Core.
- **Explicit Dependencies (`registry.rs`):** `registry::scan()` performs a fixed-point pass validating `dependencies.components` (`real-estate` -> `["listing-rules", "listing-classifier", "real-estate"]` etc.; `commerce` -> `["units"]`), flagging missing/unusable dependencies before execution.
- **Taxonomic Governance Gate (`TG-3`):** `desktop` (`desktop.open_app` etc.) and `exec` currently retain `"kind": "expert"` in active manifests pending user decision on moving routable OS tools behind an assistant/new kind (`DEC-014`).
