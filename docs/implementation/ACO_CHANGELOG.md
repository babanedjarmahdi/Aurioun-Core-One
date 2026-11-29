# ACO Architectural Alignment Changelog

All changes applied cleanly during Phases 1–7 (`2026-11-26` through `2026-11-29`) without violating ACP v1 wire compatibility, pure-Rust build constraints, or Section 15 governance gates (`TG-1..TG-5`).

---

## Round 5 — several files per request, and file tools (`2026-11-29`)

- **`core/src/api.rs`, `core/src/engine.rs`:** `/v1/ask` accepts `files: [{name, base64|text}]`
  (up to 32 files; 32 MiB body, 24 MiB per file) alongside the legacy `data`/`file_name`.
  Each file is written to `data/files/uploads/<stamp>/<name>` (its own name, one folder per
  request; same-name files get `-2`). Input templates can use `$ATTACHMENTS` (array of
  `{path,name}`), `$ATTACHMENT_PATHS`, `$ATTACHMENT_NAMES`, or the first file as
  `$ATTACHMENT` / `$ATTACHMENT_NAME`. Learned layers and the planner see the request, not
  the files' bytes; `request.text` carries a bounded (16 000 chars) view for the local model.
- **`experts-src/real-estate` (`listing.export`):** one or more files → one workbook.
  Sheet per file by default (`merge: false`), or one merged sheet with a `Source` column
  (`merge: true`). KML, CSV/TSV/TXT/MD, JSON/JSONL, XLSX, DOCX/HTML text. Sheets are named
  after the file stems, deduplicated; an existing workbook is never replaced
  (`myplaces-and-2 (2).xlsx`). Approval lists every file and its row count.
- **`experts-src/tools-native`:** `file.extract` (text from TXT/MD/CSV/TSV/JSON/JSONL/KML/
  XML/HTML/DOCX and columns/rows from XLSX; bounded text) and `file.info` (name, extension,
  size, readable). Multi-sheet `write_workbook` with CRC-32 ZIP entries; HTML and DOCX text
  extraction. The `tools` manifest is `kind: expert` so the validator allows the two
  examples-only routable capabilities (the same workaround as `desktop`/`exec`).
- **`core/src/engine.rs`:** a single routed capability with an empty `output_path` returns
  its output whole instead of being flattened into fields — `files`, `sheets`, `plan` and
  `approval_id` survive (before, a tool answer was `{}`).
- **`core/web/index.html`:** the attach button, drag-and-drop and paste accept several files
  (12 in the console); text files keep a UTF-8 copy, every file is base64; chips show each
  file with its own remove button. One text file keeps the legacy `data` path (commerce
  order parsing); several or binary files use `files`.
- **Verified live:** KML (734 KB) + CSV + JSON in one request → `listing.export` at 1.0
  (next 0.7069), approval, `myplaces-and-2.xlsx` with sheets `myplaces`, `listings`,
  `clients` (508 rows, 290,478 bytes). `file.extract` and `file.info` return their `files`
  array; tests: 91 Core, 18 tools, 5 real-estate.

---

## Round 4 — attached file → Excel, routed by the encoder (`2026-11-29`)

No new intent rule: the request "قم بتفريغ الملف في ملف اكسل وضعه على سطح المكتب" is read as a general instruction by the prefix rules, so the Core now lets a capability declared **by examples alone** take it when the text encoder's embedding is close enough (score ≥ 0.55). Without a close match the instruction still goes to the language model.

- **`core/src/engine.rs`:** an attachment is written to `data/files/uploads/<stamp>-<name>` and passed to the routed capability as `$ATTACHMENT` / `$ATTACHMENT_NAME` (`$DESKTOP` resolves to the user's real Desktop, including the OneDrive redirect). Learned layers (intent model, embeddings, keyword split) see only the user's request, never the file's bytes.
- **`core/src/understand.rs`:** `Intent::Instruct` may be overridden only by an examples-only capability (`meaning_only`); language detection uses the request, not the attachment.
- **`core/src/router.rs`:** `has_examples_only()` so the encoder is consulted for an instruction only when such a capability is installed.
- **`experts-src/real-estate` + `experts/real-estate/1.2.0`:** new `listing.export` (KML placemarks, CSV/TSV/TXT, JSON/JSONL, XLSX → XLSX), deterministic, inside a granted write folder, approval required, never overwrites an existing file (`name (2).xlsx`). Routed by its Arabic/French/English examples; the 15 examples were also added to `training/data/intents.jsonl` for the next intent-head training run.
- **`experts-src/tools-native`:** `table::parse_kml` and `table::write_xlsx` (stored ZIP with CRC-32), round-trip tested.
- **`config/aurioun.json`:** `permissions.fs_write`/`fs_read` include the Desktop so an approved export can land there. `core/web/index.html` already sends `file_name`.
- **Verified live:** request + 734 KB KML → `delegate` to `real-estate:listing.export` at 0.9854, approval recorded, 504-row workbook written to the Desktop (288,297 bytes); a second export produced `myplaces (2).xlsx`. Tests: 89 Core, 5 real-estate, 11 tools.

---

## Round 3 — optional API bearer token (`2026-11-29`)

Non-breaking per `DEC-017`: with no token configured the loopback API behaves exactly as before; mandatory enforcement remains behind `TG-4`.

- **`api.rs`, `config.rs`, `engine.rs`, `supervisor.rs`, `core/web/index.html`:** optional `api_token` / `AURIOUN_API_TOKEN` bearer authentication on `/v1/*` and `/files/*` (`GET /`, `/index.html`, `/favicon.ico`, `/v1/health` stay public), constant-time comparison over SHA-256 digests, `ErrorCode::Unauthorized` with `401` + `WWW-Authenticate`, `"api_token": "***"` in `GET /v1/config`, and `AURIOUN_API_TOKEN` removed from every component's environment. The console prompts for the token, keeps it in `localStorage`, and retries a `401` once without re-sending the rejected token.
- **Reviewer corrections after an independent security pass:** authentication now runs on the request head **before any body byte is read** (a caller could otherwise hold all 32 connection slots with a trickled 4 MiB body and never reach the check), with a regression test that sends the head alone; a configured token shorter than 16 characters is refused at startup (no failed-attempt throttling exists); `serve` prints the auth mode at startup; `docs/MANAGEMENT_API.md` states that a token in `config/aurioun.json` is readable by components, so the environment variable is preferred.
- **`memory.rs`:** `fields_to_record()` extracted from `doc_to_record()` (behaviour-preserving).
- **`build-edition.ps1`:** `-OutDir` to stage an Edition outside `dist/`.

---

## Core (`core/src/` & `core/web/` & `core/tests/`)

- **Domain Purge & Manifest-Driven Orchestration:** Removed hardcoded Algerian/French/English real-estate regexes, unit lists, compound non-starters, `"looking_for"`, `"non_specifie"`, and domain prompts from `core/src/{understand,planner,text,engine,mcp,openai}.rs`, driving them dynamically from `core/src/manifest.rs` routing metadata; replaced `openai.rs` domain formatters with generic `render_handoff_answer`.
- **Security & Approval Integrity:**
  - `api.rs`: Closed `/files/` missing-dir traversal fallback, `{id}` traversal (`registry::valid_entry_id`), `.`/`..` eval label bypasses, unbounded HTTP lines/headers, and unredacted DB passwords in `GET /v1/config` (`permissions::redact_connection`). Added scoped `tier`/`user_id`/`session_id`/`tenant_id`/`domain`/`component` support on `/v1/memory`, plus `DELETE /v1/memory/{id}` and `POST /v1/memory/compact`.
  - `runtime.rs` & `engine.rs` & `permissions.rs`: Routed `run_route_ctx` through `runtime::run`, attributed `invoke.request` events cleanly (`from = Some(&source)`) and blocked/audited `core.*`, locked `take_pending()` with `PENDING_LOCK` + `atomic_write()`, scoped `grant_for()` (`data` only with permissions, `backups` only with `fs.write`, `expert_data` only for `expert`s), and enforced Core capability ACLs & audit events on `core.approvals`, `core.events`, `core.remember`, `core.recall`.
- **Deadlock Elimination & Lifecycle State Machine (`supervisor.rs`, `osproc.rs`, `engine.rs`):**
  - Eliminated all 3 confirmed deadlocks via call-stack cycle checks (`A -> B -> A`), non-blocking `Supervisor::status()` (`try_lock` + Slot atomics), and `core.ask` depth/`stack` propagation without double-acquiring `Gate`.
  - Implemented `installed` / `started_idle` / `loaded` / `active` lifecycle state reporting, ACP `soft_unload()`, two-stage `sweep()`, `preload()` usability/circuit/`Gate`/cleanup, `diagnose()` preservation of running persistent components, persistent `errors.on_crash = "disable"` state, pre-checked permission skip inside `start_persistent()`, poisoned mutex recovery, atomic `reserved_loaded` budget tracking + immediate non-evictable `persistent` exhaustion failure, strict `min_free_ram_mb` check, and POSIX `process_group(0)` / `-pgid` process cleanup under `#[cfg(not(windows))]`.
- **Hybrid Scoped Crash-Safe Memory (`memory.rs`) & Edition Identity (`config.rs`, `engine.rs`):**
  - Replaced `BufReader::lines()` with lossy UTF-8 torn-line decoding, trailing-newline repair, `(len, mtime)` change reload, `delete`/`update`/`compact`+`.bak`, deduplication, rounded float serialization, and pre-filter `MemoryFilter` (`tier`, `edition`, `tenant_id`, `user_id`, `session_id`, `domain`, `component`).
  - Added validated `Config::edition` (`"universal"` default), Edition-namespaced storage (`data/editions/<edition>/memory.jsonl`), and `status()["edition"]`.
- **Web Console (`core/web/index.html`) & Tests:** Fixed `c.manifest`->`c.kind`/`permissions`/`persistent`, `lm.active.name`/`file`, duplicate i18n keys, `icon('loader')`, fabricated `cpuLoad` -> `Budget %`; fixed stale `2.0.0` skip in `core/tests/mcp.rs`; expanded `core/tests/supervisor.rs` and `core/src/bin/acp-fixture.rs`; created `core/tests/edition.rs`.

---

## ACP SDK, Experts, Tools, Packager & Specs

- **`experts-src/acp/src/lib.rs`:** Fixed UNC `clean()`, dangling-symlink `symlink_metadata` check in `inside()`, non-object JSON check, `UNKNOWN_CAPABILITY` before `load()`, real `load_ms`, `expert_data_dir()`, and `Core::call` error code propagation.
- **Tool/Expert Crates (`experts-src/`):**
  - `tools-native`: Implemented true lazy `loaded` state on `hello`/`load`/`unload`/`invoke`, non-load on error paths, non-object JSON checks, and XLSX ZIP entry/total size bounds (`64`/`128 MiB`).
  - `db-tool`, `web-tool`, `fs-tool`, `desktop-tool`, `exec-tool`, `telegram-pc`, `real-estate`, `llm-local-native`: Applied lexical SQL safety, SSRF redirect/IP hardening, symlink/junction loop guards, desktop approval/exe gates & screenshot removal, exec allowlist & UTF-8 cleanup, telegram owner check/no `__` bypass/`photo_path` grant/dedup, isolated `<expert_data>/feedback.jsonl` & `listing.read` `abstain: true`, child RSS telemetry, AND cancellable `WatcherThread`/`PollerThread` `unload()` + `Drop` cleanup across all 4 background-thread components (`fs`, `web`, `db`, `telegram-pc`).
- **Specs, Manifests, Lexicon, Build & Edition Tools:** Synced [`spec/PROTOCOL.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/spec/PROTOCOL.md), [`spec/component.schema.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/spec/component.schema.json), and `prices.json` `0.1.2`; updated active manifests (`listing-rules/2.6.0`, `listing-classifier/2.1.1`, `real-estate/1.2.0`, `telegram-pc/1.0.0`); updated [`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/build.ps1) to populate only `ACTIVE` version folders; hardened [`tools/edition/gateway.mjs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/tools/edition/gateway.mjs) & [`build-edition.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/tools/edition/build-edition.ps1); set explicit `edition` & offline-safe `fallback: false` in [`editions/terraflow/edition.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/editions/terraflow/edition.json); extended [`training/learn_from_feedback.py`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/training/learn_from_feedback.py) and [`tools/conformance/acp_check.py`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/tools/conformance/acp_check.py).
