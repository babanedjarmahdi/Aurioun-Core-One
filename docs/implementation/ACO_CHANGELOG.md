# ACO Architectural Alignment Changelog

All changes applied cleanly during Phases 1–7 (`2026-11-26` through `2026-11-29`) without violating ACP v1 wire compatibility, pure-Rust build constraints, or Section 15 governance gates (`TG-1..TG-5`).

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
