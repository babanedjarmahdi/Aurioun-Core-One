# ACO Dependency-Aware Implementation Roadmap (Phase 4)

**Master Authority:** [ACO_ARCHITECTURAL_CONSTITUTION.md](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_ARCHITECTURAL_CONSTITUTION.md) | [ACO_DECISION_REGISTER.md](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_DECISION_REGISTER.md)  
**Compliance Traceability:** [ACO_ARCHITECTURE_COMPLIANCE_MATRIX.md](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/audit/ACO_ARCHITECTURE_COMPLIANCE_MATRIX.md) | [ACO_GAP_ANALYSIS.md](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/audit/ACO_GAP_ANALYSIS.md)

> **Execution & Approval Rule:** Tasks in Sections 1–6 address confirmed defects, protocol mismatches, security holes, deadlocks, and architectural misalignment *within* approved principles without breaking ACP v1 or adding C/major dependencies. Tasks in **Section 7 (Governance Gates `TG-1`..`TG-5`)** touch Section 15 User Approval boundaries and remain gated pending explicit confirmation.

---

## 0. Prerequisite Recovery Safeguard

### `T0.0` — Recoverable Working-Tree Snapshot
- **Objective:** Capture full pre-implementation backup of existing `git diff`, untracked paths, and `wt-area` `listing-rules 2.7.0` edits into conversation scratch before touching any code.
- **Architectural Requirement:** Mission Section 15 Rule 15 (recoverable state before edits).
- **Affected Components:** Scratch archive only (`git diff`, no repo files altered).
- **Dependencies:** Phase 1–4 docs complete.
- **Risk / Priority:** Low / **P0 Prerequisite**
- **Responsible Agent:** Agent 0 (Principal Architect)
- **Expected Files:** Conversation `scratch/pre-alignment-baseline.patch` & `scratch/wt-area-diff.patch`
- **Required Tests:** Verify patch files non-empty and `git status` unchanged.
- **Acceptance Criteria:** Complete diff backup archived safely.
- **Rollback Strategy:** `git apply --check` / restore from saved patch files.

---

## 1. Priority 1 — Critical Security & Data Integrity Fixes (`ARCH-14`, `ARCH-11`)

### `T1.1` — Core HTTP, Path & Secret Exposure Hardening
- **Objective:** Eliminate host arbitrary file read via `/files/`, component `{id}` traversal in `registry.rs`, `.` / `..` edge cases in eval labels, unguarded header parsing, and plaintext DB secret disclosure in `GET /v1/config`.
- **Architectural Requirement:** Constitution Section 12 (`ARCH-14`).
- **Affected Components:** `aurioun-core` (`api.rs`, `registry.rs`, `engine.rs`, `web/index.html`).
- **Dependencies:** `T0.0`.
- **Risk / Priority:** Critical / **P1**
- **Responsible Agent:** Agent 5 (Security) + Agent 1 (Core)
- **Expected Files:** `core/src/api.rs`, `core/src/registry.rs`, `core/src/engine.rs`
- **Required Tests:** Unit tests for `/files/` when `data/files` does not exist, rooted paths `/files//Windows/...`, `..` traversal, single-decode check, `{id}` `..%5cdata`, DB connection credential redaction in `config_json()`.
- **Acceptance Criteria:** Missing `data/files` returns `404`; traversal & rooted `/files/` paths return `404`; invalid component IDs return `BAD_REQUEST`/`NOT_FOUND` without touching parent dirs; `GET /v1/config` masks connection credentials (`postgres://***@host/db`).
- **Rollback Strategy:** Revert localized checks in `api.rs`/`registry.rs`/`engine.rs`.

### `T1.2` — Core Approval Chain, `invoke.request`, `run_route`, Atomic Pending State & Scoped Grants
- **Objective:** Close privilege escalations in `invoke.request` (`from = None`), `Engine::run_route` (`runtime::run` bypass), race-prone non-atomic `take_pending()`, and unconditional `data`/`backups` injection into `grant_for`.
- **Architectural Requirement:** Constitution Sections 9, 12, 13 (`ARCH-11`, `ARCH-14`).
- **Affected Components:** `core` (`runtime.rs`, `engine.rs`, `permissions.rs`), `real-estate`, `desktop`, `fs`, `web`, `db`, `telegram-pc`.
- **Dependencies:** `T0.0`.
- **Risk / Priority:** Critical / **P1**
- **Responsible Agent:** Agent 5 (Security)
- **Expected Files:** `core/src/runtime.rs`, `core/src/engine.rs`, `core/src/permissions.rs`
- **Required Tests:** Security unit/integration tests proving (a) component emitting `invoke.request` for `core.approve` cannot impersonate `"user"`, (b) `delegate` routed capabilities strip `_approved` and persist `store_pending`, (c) concurrent `take_pending(id)` succeeds at most once, (d) unprivileged components (`permissions: []`) receive neither `backups` nor shared root `data` except scoped `component_data_dir` when authorized.
- **Acceptance Criteria:** Zero unapproved privilege escalation paths via `invoke.request` or `run_route`; atomic approval files; scoped per-component data dir.
- **Rollback Strategy:** Git revert per file; temporary backward-compat feature flag if legitimate internal event rules require explicit source policy.

### `T1.3` — Tool Execution & Containment Hardening (`db`, `web`, `fs`, `acp`, `tools`)
- **Objective:** Block `psql` meta-command `\!` shell escape & CTE writes (`db-tool`); block `curl -L` SSRF redirects & alt private IPs (`web-tool`); close dangling-symlink write escape, directory junction traversal & UNC `clean()` bug (`acp` + `fs-tool`); cap XLSX inflate size & fix unsafe bounds indexing (`tools-native`).
- **Architectural Requirement:** Constitution Section 12 (`ARCH-14`).
- **Affected Components:** `db-tool`, `web-tool`, `fs-tool`, `acp`, `tools-native`.
- **Dependencies:** `T0.0`.
- **Risk / Priority:** Critical / **P1**
- **Responsible Agent:** Agent 5 (Security) + Agent 2 (Experts)
- **Expected Files:** `experts-src/db-tool/src/main.rs`, `experts-src/web-tool/src/main.rs`, `experts-src/acp/src/lib.rs`, `experts-src/fs-tool/src/main.rs`, `experts-src/tools-native/src/table.rs`
- **Required Tests:** Security unit tests covering `\!` / `\i` / `\o` / `WITH ... DELETE` / literal `$1` in `db-tool`; redirect & octal/hex/IPv6-mapped/CGNAT SSRF hosts in `web-tool`; dangling symlink & `\\?\UNC\` canonicalization in `acp` & `fs-tool`; truncated/oversized ZIP rejection in `tools-native`.
- **Acceptance Criteria:** All exploit PoCs cleanly rejected with `INVALID_INPUT` without invoking OS shell/internal loopback/escaped symlinks or crashing.
- **Rollback Strategy:** Independent binary crates; revert individual crate edits.

### `T1.4` — High-Risk Action Gating (`desktop-tool`, `exec-tool`, `telegram-pc`)
- **Objective:** Require `needs_approval()` for side-effecting `desktop` actions (`open_app`, `open_url`, `type`, `keys`, `click`, `click_text`, `system.power` actions), remove rogue `%USERPROFILE%\Pictures\Screenshots` write outside `fs_write`, check resolved executable against `desktop.apps` (disallowing unrestricted shell launch when `apps: []` unless explicitly permitted), harden `exec-tool` (`clean_command` char-boundary safety, `system.kill` allowlist/approval consistency, `side_effect: true`, `args`/`timeout_ms` support), fix `telegram-pc` (`owner` check inside `telegram.handle`, remove `fname.replace("__", ".")` bypass to hidden tools, enforce `fs.read` for `photo_path`, deduplicate notifications).
- **Architectural Requirement:** Constitution Section 12 (`ARCH-14`).
- **Affected Components:** `desktop-tool`, `exec-tool`, `telegram-pc`, `config/aurioun.example.json`.
- **Dependencies:** `T1.2`.
- **Risk / Priority:** High / **P1**
- **Responsible Agent:** Agent 5 (Security) + Agent 2 (Experts)
- **Expected Files:** `experts-src/desktop-tool/src/main.rs`, `experts-src/exec-tool/src/main.rs`, `experts-src/telegram-pc/src/main.rs`
- **Required Tests:** First-ever Rust unit + ACP integration tests in `exec-tool` and `telegram-pc` + expanded `desktop-tool` tests verifying approval plans, owner enforcement, tool allowlists, UTF-8 `clean_command`, and screenshot confinement.
- **Acceptance Criteria:** Zero unapproved app launches, keystrokes, system power actions, unauthenticated callback approvals, or arbitrary `photo_path` reads.
- **Rollback Strategy:** Per-component binary rollback via `experts/<id>/HISTORY`.

### `T1.5` — Edition Gateway & Packager Security Remediation
- **Objective:** Move rate-limiting before heavy work / handle trusted proxy headers properly in `tools/edition/gateway.mjs`, stop `build-edition.ps1 -Zip` from packaging `dist/editions/<name>/data/` (`gateway-token` secret leak), and restrict `edition.json` gateway surface safely.
- **Architectural Requirement:** Constitution Sections 10, 12 (`ARCH-12`, `ARCH-14`).
- **Affected Components:** `tools/edition/gateway.mjs`, `tools/edition/build-edition.ps1`, `editions/terraflow/edition.json`.
- **Dependencies:** `T0.0`.
- **Risk / Priority:** High / **P1**
- **Responsible Agent:** Agent 5 (Security)
- **Expected Files:** `tools/edition/gateway.mjs`, `tools/edition/build-edition.ps1`, `editions/terraflow/edition.json`
- **Required Tests:** Node integration test (`node --test`) verifying brute-force 429 throttling on unauthenticated calls, forwarded header extraction behind loopback proxy, and verification that `-Zip` output excludes `data/gateway-token` / `data/logs`.
- **Acceptance Criteria:** Zero secret files inside redistributable edition zip; unauthenticated bursts return `429`.
- **Rollback Strategy:** Revert script changes cleanly.

---

## 2. Priority 2 — Core/Expert Responsibility Alignment & Orchestrator Fixes (`ARCH-01`, `ARCH-02`)

### `T2.1` — Purge Domain Leakage From Core Understanding, Planner & Prompts
- **Objective:** Remove hardcoded Algerian `PHONE` regex, real-estate `QUANTITY_UNITS`, `listing.analyze`/`data.analyze` special branches, `INSTRUCT_PREFIXES` `"حلل"` exclusion, planner `STARTERS`/`NOT_A_VERB`/`REMEMBER_REF` real-estate literals, `engine.rs` `"looking_for"`/`"non_specifie"` & hardcoded fallback prompt tool names, `mcp.rs` `"listing_*"`, and `text.rs` domain stopwords (`vendre`/`louer`/`sale`/`rent`), driving all equivalent deterministic routing/splitting behavior generically from Expert manifests (`manifest.rs`) without altering external `ask` behavior.
- **Architectural Requirement:** Constitution Sections 2, 3 (`ARCH-01`).
- **Affected Components:** `core` (`manifest.rs`, `understand.rs`, `planner.rs`, `engine.rs`, `mcp.rs`, `text.rs`), `spec/component.schema.json`, `experts/{listing-rules,listing-classifier,real-estate,commerce}/`.
- **Dependencies:** `T1.2`, `T3.3` (schema sync).
- **Risk / Priority:** High / **P2**
- **Responsible Agent:** Agent 1 (Core) + Agent 2 (Experts)
- **Expected Files:** `core/src/{manifest,understand,planner,engine,mcp,text}.rs`, affected active `component.json`s
- **Required Tests:** All existing Core intent/planner/routing/orchestrator tests pass with zero domain literals in `core/src/` production code; regression tests verifying Arabic/French/English listings, `"سجل عقاري"`, derived `"سعر المتر"`, and `property.search` chaining behave identically through manifest declarations.
- **Acceptance Criteria:** `rg` across production `core/src/` confirms zero domain-specific property/order/phone/country constants outside `#[cfg(test)]`; all routing/splitting behavior preserved.
- **Rollback Strategy:** Manifest-driven fields are additive/optional; revert commits if regression occurs.

### `T2.2` — Decouple OpenAI Adapter & Repair/Generalize Web Console (`index.html`)
- **Objective:** Replace `openai.rs` hardcoded `orders`/`looking_for`/`dzd_per_m2` formatting with generic structured answer rendering (optionally reading expert formatting metadata/fields cleanly); fix `core/web/index.html` bugs (`Entry::to_json` / `manifest` mismatch, `lm.active.model`/`path` keys, `icon('loader')` DOM object bug, duplicate `run_btn`/`caller` i18n keys, fabricated `cpuLoad`, missing `blind_listings` discrepancy); clean Core-vs-eval coupling cleanly.
- **Architectural Requirement:** Constitution Sections 2, 3 (`ARCH-01`, `ARCH-18`).
- **Affected Components:** `core/src/openai.rs`, `core/src/registry.rs` (`Entry::to_json` adding `kind`/`persistent`/`permissions` summary cleanly or updating UI), `core/web/index.html`, `core/src/api.rs`.
- **Dependencies:** `T1.1`, `T2.1`.
- **Risk / Priority:** Medium / **P2**
- **Responsible Agent:** Agent 1 (Core)
- **Expected Files:** `core/src/openai.rs`, `core/src/registry.rs`, `core/web/index.html`
- **Required Tests:** `openai.rs` formatting unit tests for generic conflict/abstention/table/record outputs; `registry.rs` JSON shape tests; JS syntax/lint check on `web/index.html` script.
- **Acceptance Criteria:** Zero domain field hardcoding in `openai.rs`; Control Panel displays true `kind`/`permissions`/`persistent` badges and active LLM `model`/`path`.
- **Rollback Strategy:** Self-contained formatting and UI edits; trivially revertible.

### `T2.3` — Orchestrator Conflict Resolution & Step Substitution Precision Fixes
- **Objective:** Fix `orchestrator.rs` source-key collisions (`<component>:<capability>` instead of component ID alone), stop null `{label: null, confidence: 0.3}` fields from poisoning overall confidence, fix fallback-only result status, preserve `"partial"` alongside conflicts/uncertainty, and fix `engine.rs` `StepKind::Derived` word-boundary field substitution.
- **Architectural Requirement:** Constitution Sections 2, 13 (`ARCH-02`).
- **Affected Components:** `core/src/orchestrator.rs`, `core/src/engine.rs`.
- **Dependencies:** `T0.0`.
- **Risk / Priority:** Medium / **P2**
- **Responsible Agent:** Agent 1 (Core)
- **Expected Files:** `core/src/orchestrator.rs`, `core/src/engine.rs`
- **Required Tests:** Unit tests for same-component two-capability accuracy maps, fallback-only response, partial+conflict combined status, `price` vs `price_per_m2` prefix substitution.
- **Acceptance Criteria:** All existing + new orchestrator & planner substitution tests pass.
- **Rollback Strategy:** Isolated logic fixes inside `orchestrator.rs` / `engine.rs`.

---

## 3. Priority 3 — ACP Contracts, Deadlocks & Component Independence (`ARCH-04`, `ARCH-05`, `ARCH-06`, `ARCH-15`)

### `T3.1` — Deadlock Elimination (`A -> B -> A` Cycle Guard, Non-Blocking `status()`, `core.ask` Context Propagation)
- **Objective:** Eliminate all 3 confirmed deadlocks: propagate call chain (`stack: &[&str]`) across `Caller` & `Dispatch` (including `core.ask`!) rejecting `A -> B -> A` recursion and avoiding double-acquiring `Gate` permit at depth `> 0`; refactor `Supervisor::status()` (`core.status`) to never block on `Slot.state` Mutex (`try_lock` + atomic/snapshot counters) so `telegram-pc` `/status` never deadlocks.
- **Architectural Requirement:** Constitution Sections 5, 14 (`ARCH-15`).
- **Affected Components:** `core/src/supervisor.rs`, `core/src/runtime.rs`, `core/src/engine.rs`, `experts-src/telegram-pc/src/main.rs`.
- **Dependencies:** `T1.2`.
- **Risk / Priority:** Critical / **P3**
- **Responsible Agent:** Agent 4 (Lifecycle/Perf) + Agent 1 (Core)
- **Expected Files:** `core/src/supervisor.rs`, `core/src/runtime.rs`, `core/src/engine.rs`
- **Required Tests:** Real integration tests using enhanced `acp-fixture` (`core/tests/supervisor.rs`): `A -> B -> A` nested call rejected cleanly before timeout; `A` calling `core.status` mid-invoke completes immediately without deadlock; `A` calling `core.ask` under `max_concurrency = 1` does not deadlock `Gate`.
- **Acceptance Criteria:** Zero hangs across all 3 deadlock scenarios under concurrent `supervisor.rs` integration runs.
- **Rollback Strategy:** Self-contained call-stack & non-blocking status snapshot edits.

### `T3.2` — ACP v1 Protocol Conformance Fixes (`acp` SDK, `tools-native`, `supervisor.rs`, `llm-local`, `real-estate`)
- **Objective:** Fix `tools-native` custom loop to implement true lazy loading (`loaded: false` before `load` and after `unload`); fix `acp::serve` to validate capabilities BEFORE `load()`, report elapsed `load_ms`, preserve Core error codes in `Core::call`, validate JSON object envelope; check `hello.protocol == 1` and parse events via `serde_json` (not `starts_with`) in `Supervisor`; add JSON-object guard & child RSS measurement to `llm-local-native`; return `abstain: true` in `real-estate:listing.read` on adapter/model failure; fix `listing-rules` / `real-estate` explicit abstention/lexicon version sync (`0.1.2`).
- **Architectural Requirement:** Constitution Sections 5, 6, 13 (`ARCH-04`, `ARCH-05`).
- **Affected Components:** `acp`, `tools-native`, `supervisor.rs`, `llm-local-native`, `real-estate`, `listing-rules-native`.
- **Dependencies:** `T0.0`.
- **Risk / Priority:** High / **P3**
- **Responsible Agent:** Agent 2 (Experts) + Agent 4 (Lifecycle)
- **Expected Files:** `experts-src/acp/src/lib.rs`, `experts-src/tools-native/src/main.rs`, `core/src/supervisor.rs`, `experts-src/llm-local-native/src/main.rs`, `experts-src/real-estate/src/main.rs`, `experts/{listing-rules/2.6.0,real-estate/1.2.0}/model/prices.json`
- **Required Tests:** Extend `acp_check.py` to test non-`texts` components (`tools`, `reason`, `units`, `real-estate`, `commerce`, `exec`, `desktop`) -> all pass lazy load, unknown cap (`UNKNOWN_CAPABILITY` before `load`), malformed JSON, and unload; `supervisor.rs` protocol version mismatch (`protocol: 2`) test; unit tests for `real-estate`.
- **Acceptance Criteria:** 100% of components pass ACP `hello`/`health`/`load`/`unload`/`unknown_cap`/`shutdown` probes cleanly; `protocol != 1` rejected as `INCOMPATIBLE`.
- **Rollback Strategy:** Per-crate reverts; rollback versions in `experts/` untouched.

### `T3.3` — Schema/Spec Sync, Explicit Dependencies, Provider Selection & Build Immutability
- **Objective:** Synchronize `spec/component.schema.json` with `core/src/manifest.rs` + synchronize `spec/PROTOCOL.md` with ACP v1 bidirectional `call`/`event`; declare actual `dependencies.components` on `real-estate`/`commerce` & surface missing-dependency diagnostics cleanly in `registry::read_entry`; upgrade `runtime::run` provider selection (healthy/circuit-aware/fallback rather than raw alphabetical first); fix `build.ps1` so compiling workspace binaries copies to ACTIVE versions ONLY (never overwriting older immutable rollback folders) and reconciles `exec/1.0.0/bin/exec.exe`. Also decouple `real-estate` static Rust coupling on `listing-rules` where safe (or formalize pure data lexicon loader crate).
- **Architectural Requirement:** Constitution Sections 3, 4, 6, 16 (`ARCH-03`, `ARCH-04`, `ARCH-06`).
- **Affected Components:** `spec/{PROTOCOL.md,component.schema.json}`, `core/src/{registry,manifest,runtime}.rs`, `experts/{real-estate,commerce}/`, `build.ps1`, `experts-src/real-estate/`.
- **Dependencies:** `T2.1`, `T3.2`.
- **Risk / Priority:** Medium / **P3**
- **Responsible Agent:** Agent 2 (Experts) + Agent 8 (Docs)
- **Expected Files:** `spec/PROTOCOL.md`, `spec/component.schema.json`, `core/src/{registry,manifest,runtime}.rs`, `build.ps1`, manifests
- **Required Tests:** Automated schema validation against ALL installed active `component.json` files (`0` errors); `registry.rs` missing-dependency test; `runtime.rs` secondary healthy provider failover test; `build.ps1` preserves `2.0.0` binary hash while updating active version.
- **Acceptance Criteria:** Zero schema validation errors across all manifests; rollback version binaries stay immutable.
- **Rollback Strategy:** Revert script/schema updates cleanly.

---

## 4. Priority 4 & 8 — Lifecycle, Resource Scheduling & Cross-Platform Concurrency (`ARCH-07`, `ARCH-16`, `ARCH-15`)

### `T4.1` — Complete Lifecycle State Machine, ACP `unload` & Shutdown Integrity
- **Objective:** Track `Installed`, `StartedIdle`, `Loaded`, `Active` cleanly per slot; call ACP `unload` cleanly on `idle_unload_s` / light eviction before escalating to `shutdown`; fix `Supervisor::preload()` (circuit check, `Gate`, cleanup on `load` error); fix `Engine::diagnose()` so running/persistent slots are not killed; fix `errors.on_crash: "disable"` behavior cleanly; avoid spawning persistent components lacking configured permissions (log clean skipped diagnostic instead of synthetic `failures = 1`); handle poisoned `SlotState` mutexes gracefully without panics; cancel polling threads cleanly in `fs`/`web`/`db`/`telegram-pc` on `unload`/`shutdown`; improve `osproc.rs` POSIX process-group kill (`setpgid`/`killpg` behind `#[cfg(unix)]`).
- **Architectural Requirement:** Constitution Sections 7, 14, 15 (`ARCH-07`, `ARCH-15`, `ARCH-16`).
- **Affected Components:** `core/src/{supervisor,engine,osproc}.rs`, `experts-src/{fs-tool,web-tool,db-tool,telegram-pc}/src/main.rs`.
- **Dependencies:** `T3.1`, `T3.2`.
- **Risk / Priority:** High / **P4**
- **Responsible Agent:** Agent 4 (Lifecycle/Perf)
- **Expected Files:** `core/src/{supervisor,engine,osproc}.rs`, watcher components
- **Required Tests:** `supervisor.rs` integration tests verifying `Loaded` vs `StartedIdle` after `unload`, `diagnose()` leaving running persistent slot alive, failed `preload` cleanup, and cancellation-clean `unload` -> reload cycles.
- **Acceptance Criteria:** Zero hung threads on `unload`, accurate `status()` lifecycle state visibility, zero panics on crash/poisoning.
- **Rollback Strategy:** Keep `shutdown` fallback path intact if ACP `unload` fails/times out.

### `T4.2` — Live-RSS Admission & `Gate` Contention Fix
- **Objective:** Track live `tree_rss_mb` alongside static `loaded_mb`; fix `admit()` busy-wait while holding `self.admission` behind non-evictable persistent slots (timeout fast / skip non-evictable waits); enforce `min_free_ram_mb` exhaustion accurately (`RESOURCE_EXHAUSTED` instead of ignoring empty eviction loop when RAM dangerously low); release `Gate` cleanly before contended single-slot locks or handle contention safely; support explicit multiplexed `concurrency > 1` or validate `1` cleanly.
- **Architectural Requirement:** Constitution Sections 14, 15 (`ARCH-15`, `ARCH-16`).
- **Affected Components:** `core/src/supervisor.rs`, `core/src/models.rs`.
- **Dependencies:** `T4.1`.
- **Risk / Priority:** Medium / **P4**
- **Responsible Agent:** Agent 4 (Lifecycle/Perf) + Agent 6 (AI Runtime)
- **Expected Files:** `core/src/supervisor.rs`
- **Required Tests:** Concurrent saturation test (`2+` slow requests on component A + fast request on component B), non-evictable persistent budget exhaustion test returning `RESOURCE_EXHAUSTED` fast instead of blocking unrelated starts.
- **Acceptance Criteria:** Fast components unstarved when slow component busy; admission returns deterministic error without hanging `admission` lock.
- **Rollback Strategy:** Revert admission refinements independently.

---

## 5. Priority 5 — Hybrid Memory Hardening & Isolation Foundation (`ARCH-08`, `ARCH-09`, `ARCH-10`, `ARCH-11`)

### `T5.1` — Crash-Safe Scoped `FileMemory` (Tier A) & Per-Expert Isolated Domain Storage (Tier B) + Tier C Separation
- **Objective:** Keep zero C dependencies (`DEC-012`) while transforming `FileMemory` (`core/src/memory.rs`) and `Engine` memory Governance:
  1. **Crash Safety & Compaction:** UTF-8-tolerant torn-line reader (`read_until(b'\n')` + `from_utf8_lossy` / strip trailing corrupted tail), newline-repair guard on append, advisory file lock + reload-on-mtime-change (preventing multi-process CLI/serve ID collisions), rounded decimal vector JSON format (reducing 4 KB+ float bloat & preserving exact live/reload vectors), deduplication + `delete` / `update` / `compact` methods on `MemoryProvider`, explicit `source` retention on `search`.
  2. **Hybrid 3-Tier Scoping & Governance:** Add optional backward-compatible metadata fields on shared memory records (`tier`, `edition`, `tenant_id`, `user_id`, `session_id`, `domain`, `component`); add optional scope filters to `search`; enforce `Engine::core_capability` ACLs and audit logging on `core.recall`, `core.remember`, `core.events`, `core.approvals`, `core.ask`; give authorized Experts isolated per-component data directories (`<data>/experts/<id>/`) cleanly via explicit permission grants instead of leaking shared `data/`; update `real-estate:listing.feedback` to write under isolated `experts/real-estate/` (not raw shared `data/feedback/`) and restrict `property.search` memory lookup cleanly via scoped search rather than global unfiltered dump; remove/gate unauthenticated repo `eval` mutations from production runtime paths.
- **Architectural Requirement:** Constitution Sections 8, 9, 12 (`ARCH-08`, `ARCH-09`, `ARCH-10`, `ARCH-11`).
- **Affected Components:** `core/src/{memory,permissions,engine,api,mcp}.rs`, `experts-src/real-estate/src/main.rs`, `training/learn_from_feedback.py`.
- **Dependencies:** `T1.2`, `T2.1`.
- **Risk / Priority:** High / **P5**
- **Responsible Agent:** Agent 3 (Memory) + Agent 5 (Security)
- **Expected Files:** `core/src/{memory,engine,permissions,api,mcp}.rs`, `experts-src/real-estate/src/main.rs`
- **Required Tests:** Mandatory Section 10.5 Memory Isolation tests (cross-user, cross-session, cross-edition, unauthorized cross-expert `core.recall` rejected & audited; UTF-8 torn tail + missing trailing `\n` recovery; concurrent multi-process write uniqueness; delete & compact persistence).
- **Acceptance Criteria:** All 10.5 memory isolation, recovery, and CRUD tests pass while preserving legacy existing `memory.jsonl` notes seamlessly via backward-compatible field defaults.
- **Rollback Strategy:** Append-only legacy fields remain readable cleanly; fallback migration copy preserved before compaction.

---

## 6. Priority 6 & 7 — Edition Boundaries & Model Runtime Alignment (`ARCH-12`, `ARCH-13`)

### `T6.1` — Edition Identity, Isolation & Complete Edition Packaging
- **Objective:** Add first-class `edition` identity & boundary fields to `core/src/config.rs` (default `"universal"`), include Edition namespace automatically in memory/data/status isolation, fix `tools/edition/build-edition.ps1` so `terraflow` edition explicitly pins/validates its `language_model` & adapter availability (or explicitly disables fallback when unbundled under `net.enabled: false`), sync `lexicon/real-estate/prices.json` `0.1.2` cleanly, and align `editions/terraflow/edition.json` claims with gateway truth.
- **Architectural Requirement:** Constitution Sections 10, 11 (`ARCH-12`, `ARCH-13`).
- **Affected Components:** `core/src/{config,engine,models}.rs`, `editions/terraflow/edition.json`, `tools/edition/build-edition.ps1`, `build.ps1`.
- **Dependencies:** `T1.5`, `T5.1`.
- **Risk / Priority:** Medium / **P6**
- **Responsible Agent:** Agent 6 (AI Runtime) + Agent 2 (Experts)
- **Expected Files:** `core/src/config.rs`, `tools/edition/build-edition.ps1`, `editions/terraflow/edition.json`, `experts-src/llm-local-native/src/main.rs`
- **Required Tests:** Real multi-edition isolation integration tests (`core/tests/edition.rs` spawning distinct Edition profiles cleanly verifying component exclusions, config separation, and memory isolation).
- **Acceptance Criteria:** Multi-edition tests verify zero cross-edition leakage and accurate unavailable-component handling.
- **Rollback Strategy:** `edition` config defaults cleanly to `"universal"`.

---

## 7. Governance-Gated Decisions Requiring Explicit User Approval (Section 15)

| Gate ID | Decision Summary & Conflict | Options / Alternatives | Impact / Consequences | Recommendation (Requires Approval) |
|---|---|---|---|---|
| **`TG-1`** | **Git Branches & Dirty Tree Reconciliation (`DEC-015`):** Current repo (`aurioun/tools-experts-lora` `d78b8e1` + 49 dirty files) diverges from `main` (`174261d` with `core/src/actions.rs`) and `wt-area` (`listing-rules 2.7.0`); `exec/1.0.0/component.json` declares missing `shell.script`; `config/aurioun.json` enables `exec`+`desktop`+`net`. | A) Keep `core/src/actions.rs` out of Core (aligned with Constitution Section 2), remove/deprecate `shell.script` from `exec` manifest (or implement safely in an external tool if desired), pull `listing-rules 2.7.0` from `wt-area`, restore D7/D9 safe defaults (`exec.enabled: false`, `desktop.enabled: false`); B) Implement `shell.script` inside `exec-tool` keeping `actions.rs` (violates Core separation). | Removing undeclared `shell.script` changes `exec` capability list; importing `2.7.0` updates extraction rules (`yard_area_m2`); resetting `config/aurioun.json` disables local `exec`/`desktop` until opted in. | **Approve Option A** (or clarify whether `shell.script` must live inside `exec-tool` behind strict approvals). Never lose `wt-area` or dirty edits (`T0.0` preserves all). |
| **`TG-2`** | **`SQLite` vs Pure-Rust Storage Engine (`DEC-012`):** `REAL_ESTATE_AUDIT_AR.md` D1 proposed SQLite inside `real-estate`; build host lacks a C compiler and `dlltool` fails, blocking `rusqlite`. | A) Keep zero C dependencies (`FileMemory` + pure-Rust atomic indexed store or pure-Rust crate like `redb`/`fjall` OR external `sqlite3.exe`/`psql.exe` ACP tool); B) Install MinGW/MSVC C toolchain and add `rusqlite` dependency. | Option B introduces C toolchain requirements across build machines (`CONTRACT / MAJOR DEP`). Option A preserves single-toolchain baseline builds. | **Approve Option A (pure-Rust indexed store / external CLI tool)** unless you specifically wish to mandate MSVC/GCC + `rusqlite`. |
| **`TG-3`** | **Taxonomy of Routable System Tools (`DEC-014`):** `manifest.rs:294` forbids `"kind": "tool"` from `routing`, forcing `desktop` & `exec` to declare `"kind": "expert"`. | A) Introduce distinct `"system-tool"` kind or lift routing ban on `"tool"` ONLY with mandatory Core approval policy metadata; B) Keep `"tool"` non-routable and route PC/OS requests through a dedicated orchestrator/assistant Expert (`pc-assistant`), leaving `desktop`/`exec` as pure `"tool"`s. | Option B matches `TOOLS_AND_EXPERTS.md` cleanest architectural boundary without exposing privileged tools directly to noisy semantic routing; updates manifests. | **Recommend Option B (reclassify `desktop` & `exec` as pure `tool`s, or add controlled `"routable_tool"` schema flag if direct routing wanted)**. |
| **`TG-4`** | **Loopback HTTP Auth & Local Endpoint Breaking Changes (`DEC-017`):** Core `127.0.0.1:7311` has zero authentication (`eval/run.py`, `system_bench.py`, OpenCode rely on unauthenticated loopback today). | A) Add optional bearer auth (`api_token` / `AURIOUN_API_TOKEN` env) plus CSRF/Host fixes while keeping unauthenticated opt-out explicit on loopback; B) Enforce mandatory token auth on ALL mutating `/v1/*` routes by default. | Option B breaks existing local callers/scripts unless updated together. | **Approve Option A first (opt-in/generated session token UI)**, migrating local clients cleanly before enforcing mandatory local auth (B). |
| **`TG-5`** | **Model Retraining / Encoder Swap / Classifier Rollback (`DEC-016`):** Classifier `2.1.1` vs `2.0.0`, `multilingual-e5-small` Darija upgrade, and `RE-Gold-v1` collection require offline training/datasets. | A) Keep current model weights in code alignment phase, fix interfaces/abstain/eval harnesses cleanly, run datasets offline later; B) Immediate switch back to `listing-classifier ACTIVE = 2.0.0`. | Reversing `2.1.1 -> 2.0.0` alters `orchestrator` RE-Gold `accuracy` resolution. | **Approve deferring offline model retraining** while confirming whether `listing-classifier` `ACTIVE` should revert to `2.0.0` now. |

---

## 8. Phases 6–8 — Verification, Benchmarks & Complete Engineering Documentation

- **`T7.1` (Phase 6 Testing):** Execute comprehensive real & unit suites covering Sections 10.1–10.10 (including 4 previously 0-test crates + `acp_check.py` generalization + security/deadlock/memory-isolation/edition tests) -> produce `docs/testing/{ACO_TEST_STRATEGY,ACO_TEST_RESULTS,ACO_REGRESSION_REPORT}.md`.
- **`T7.2` (Phase 7 Performance):** Run `system_bench.py`, `acp_check.py`, idle/loaded/unloaded RSS & cold/warm latency measurements -> produce `docs/testing/ACO_PERFORMANCE_REPORT.md` (explicitly qualifying untested Machine A/B & 4 GB profiles).
- **`T7.3` (Phase 8 Final Documentation):** Produce the full Section 12 `docs/` suite (`README.md`, `architecture/*`, `audit/*`, `implementation/*`, `testing/*`, `operations/*`, `final/*` including `ACO_FINAL_ENGINEERING_REPORT.md`).
