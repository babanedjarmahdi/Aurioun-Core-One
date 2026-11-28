# ACO Architectural Decision Register (Phase 3)

**Governance Rule:** Statuses follow strict historical verification (`APPROVED`, `PROPOSED`, `REJECTED`, `SUPERSEDED`, `UNRESOLVED`). Proposals and unresolved items are **never** silently upgraded to `APPROVED`.

---

## DEC-001: Native Rust Core + Process-Isolated Components over ACP v1 Stdio JSON Lines
- **Status:** `APPROVED`
- **Reasoning:** Isolates crashes, memory leaks, native libs, and third-party runtimes (Python/Node/C++ DLLs) without FFI fragility; minimal dependencies (`serde`, `serde_json`, `regex`).
- **Affected Components:** `core/`, `spec/PROTOCOL.md`, `experts-src/acp`, all 15 components.
- **Consequences:** 1–2 ms IPC overhead per invocation; guarantees process-level containment and independent language choice per Expert.
- **Historical Evidence:** `docs/ARCHITECTURE.md:106-107`, `spec/PROTOCOL.md:1-113`, commits `0284118`..`2806e90`.
- **Follow-Up Requirements:** Fix `tools-native` lazy-load/unload violation, check `hello.protocol == 1` in `Supervisor::spawn`, and check capability existence before `load()` in `acp::serve`.

## DEC-002: Salvage Boundary — Keep Rules & Classifier, Exclude Monorepo Placeholders
- **Status:** `APPROVED`
- **Reasoning:** Original TerraFlow monorepo ASR/OCR/vision/video "experts" were canned mocks with 7–82 KB dummy files.
- **Affected Components:** `experts/listing-rules`, `experts/listing-classifier`, Core capabilities.
- **Consequences:** ACO starts cleanly with working extractors/classifiers; ASR/OCR/vision/video remain unimplemented (`not present`).
- **Historical Evidence:** `docs/AUDIT.md:18-34`, `STATUS.md:64`.
- **Follow-Up Requirements:** Maintain clean separation when real future Experts are authored.

## DEC-003: Windows Job Objects for Process-Tree Kill, Memory Ceiling & Crash Suppression
- **Status:** `APPROVED`
- **Reasoning:** Multi-process workers (`python.exe` venv launcher, `llama-server.exe`, `curl.exe`, `psql.exe`) spawn child processes that orphan under simple child kills.
- **Affected Components:** `core/src/osproc.rs`, `core/src/supervisor.rs`.
- **Consequences:** Strong containment on Windows; non-Windows POSIX path (`osproc.rs:256-295`) currently only kills root PID and ignores memory ceiling.
- **Historical Evidence:** `docs/ARCHITECTURE.md:108`, `spec/PROTOCOL.md:79-83`, `core/tests/supervisor.rs:124-174`.
- **Follow-Up Requirements:** Implement POSIX process-group cleanup (`setpgid`/`killpg`) cleanly where cross-platform compatibility is claimed.

## DEC-004: Native Rust Rewrite + CPUID-Dispatched SIMD Kernels (`Baseline SSE2`, `AVX`, `AVX2+FMA`)
- **Status:** `APPROVED`
- **Reasoning:** Eliminates 2.7 s Python import startup and 827 MB committed BLAS overhead while keeping binary portability down to Sandy Bridge (AVX-only) CPUs.
- **Affected Components:** `experts-src/aurioun-kernels`, `listing-classifier-native`, `text-encoder-native`, `listing-rules-native`.
- **Consequences:** All binaries compile for baseline `x86-64` and dispatch SIMD at runtime with verified `<= 4.5e-6` numerical parity.
- **Historical Evidence:** `docs/ARCHITECTURE.md:112-113,120-126`, `docs/COMPATIBILITY.md:5-15`, `docs/BENCHMARKS.md:55-108`.
- **Follow-Up Requirements:** Execute physical hardware tests on Machine A (`i5-6th`) and Machine B (`i3-2nd` 4 GB) when hardware is available.

## DEC-005: Immutable Side-by-Side Component Versioning (`ACTIVE`, `HISTORY`, `DISABLED`)
- **Status:** `APPROVED`
- **Reasoning:** Enables atomic GUI/CLI install, activation, rollback, and disable operations without mutating Core.
- **Affected Components:** `core/src/registry.rs`, `build.ps1`, `experts/`.
- **Consequences:** Clean rollback guarantees—*currently violated by `build.ps1:21-32`*, which copies new binaries into all historical version folders (`2.0.0`, `2.1.0`, `2.1.1`).
- **Historical Evidence:** `docs/ARCHITECTURE.md:110`, `spec/PROTOCOL.md:102-113`.
- **Follow-Up Requirements:** Restrict `build.ps1` binary copy to matching/ACTIVE versions (or build versioned artifacts cleanly without overwriting historical rollbacks).

## DEC-006: Optional Local MoE Language Model (`llm-local` + `llama.cpp`) Over Ollama
- **Status:** `APPROVED` *(superseding initial Ollama design for Core generation)*
- **Reasoning:** Bundled SHA256-verified `llama.cpp` avoids external Ollama installation, enables MoE RAM/active-param ranking, and marks fallback generation `verified: false`.
- **Affected Components:** `core/src/models.rs`, `config/models.json`, `experts/llm-local`, `docs/INTEGRATIONS.md:101-119`, `docs/LANGUAGE_MODELS.md`.
- **Consequences:** Initial Ollama ACP component (`experts/ollama-llm`) is `SUPERSEDED` for local Core fallback; Core requires zero external Ollama/Hermes install and zero dev-agent (Gemini) runtime linkage.
- **Historical Evidence:** Commit `bbab12a`, `STATUS.md:21`, `docs/LANGUAGE_MODELS.md`, `docs/INTEGRATIONS.md:101-119`.
- **Follow-Up Requirements:** Add automated tests & live `rss_mb` reporting to `llm-local-native`, clarify external provider routing in `telegram-pc`.

## DEC-007: Core vs Domain Separation + Bidirectional ACP Extensions (`call` & `event`)
- **Status:** `APPROVED`
- **Reasoning:** Core must orchestrate (`understand`, `plan`, `reconcile`, `permissions`, `approvals`, `events`) while domain Experts (`real-estate`, `commerce`, `telegram-pc`) and reusable Tools (`fs`, `web`, `db`, `reason`, `tools`) handle domain logic and side effects cleanly over ACP.
- **Affected Components:** `core/src/`, `experts-src/acp`, `spec/PROTOCOL.md`, all tools/experts.
- **Consequences:** Domain creep re-entered Core (`understand.rs`, `planner.rs`, `engine.rs`, `openai.rs`, `mcp.rs`, `web/index.html`, and `actions.rs` on `main`), violating this decision.
- **Historical Evidence:** Commit `2806e90`, `docs/TOOLS_AND_EXPERTS.md:1-167`, `docs/ROUTING.md`.
- **Follow-Up Requirements:** Extract all domain logic/UI/vocab leakage out of Core back into manifests/Experts cleanly while preserving behavior.

## DEC-008: Accuracy-Based Conflict Resolution (`RESOLVE_MARGIN = 0.05`) & `is_record` Routing Shield
- **Status:** `APPROVED` *(with follow-up refinement open)*
- **Reasoning:** Static conflict reporting broke ~25% of real listings when classifier labels lagged behind `listing-rules` lexicons; `RESOLVE_MARGIN = 0.05` resolves conflicts transparently only on clearly superior measured accuracy; `is_record` prevents unit conversion semantic routing from hijacking multi-line/phone listings.
- **Affected Components:** `core/src/orchestrator.rs`, `core/src/manifest.rs`, `core/src/understand.rs`, `spec/component.schema.json`.
- **Consequences:** `status` conflicts (`0.99` vs `0.95`, margin `0.04`) stay `conflict`; hardcoding Algerian `PHONE` regex and `listing.analyze` inside Core `understand.rs` violates Domain Sovereignty (`ARCH-01`).
- **Historical Evidence:** Commit `f344915`, `docs/STATUS_REPORT_2026-11-24_AR.md:137-183`.
- **Follow-Up Requirements:** Generalize `is_record`/shield patterns via manifest routing rules (`understand.rs` -> `manifest.rs`) so Core carries no domain phone regex or hardcoded `listing.analyze`.

## DEC-009: Owner Real-Estate Lexicon Rules (`property-types.json`, `prices.json`) & Consolidated Price Reader
- **Status:** `APPROVED`
- **Reasoning:** Owner-confirmed Algerian conventions (`كركاس` & `منزل` distinct types; land sub-types verbatim; stages `سومي فيني` / `بلاطفورم`; price priority `اخر كلام > طالب > عطاو`; `price_per_meter` DA shorthand; `listing-rules-native/src/price.rs` as single price parser).
- **Affected Components:** `lexicon/real-estate/*.json`, `listing-rules-native`, `real-estate`.
- **Consequences:** `construction_state` separate field was `REJECTED`; MoE language-family plugin split for 4 initial languages (`ar/fr/en/Darija`) was `REJECTED`; `listing-rules` 2.0 JS exact-bug-parity was `SUPERSEDED` (from 2.2.0 onward); static Cargo linkage of `listing-rules-native` inside `real-estate` introduced hidden upgrade coupling.
- **Historical Evidence:** Commit `31a7687`, `docs/REAL_ESTATE_AUDIT_AR.md:42-65,103-184`, `experts/listing-rules/2.3.0..2.6.0/`.
- **Follow-Up Requirements:** Synchronize stale `0.1.1` copies in `experts/listing-rules/2.6.0/model/` & `experts/real-estate/1.2.0/model/` with `lexicon/` `0.1.2`; prefer pure-data/ACP separation between `real-estate` and `listing-rules`.

## DEC-010: `listing.read` (LoRA LLM Listing Voter) Excluded from Automatic Routing
- **Status:** `REJECTED` *(as automatic voter/fallback)* / `APPROVED` *(as direct on-demand capability only)*
- **Reasoning:** Validation gain failed to improve blind-set final accuracy while adding ~20x latency (`1.07s` vs `0.05s`) and introducing noise conflicts.
- **Affected Components:** `experts/real-estate/1.2.0/component.json`, `docs/LANGUAGE_MODELS.md:190-223`.
- **Consequences:** Keep `listing.read` unrouted by default; only invocable explicitly via `/v1/invoke` or MCP.
- **Historical Evidence:** `docs/LANGUAGE_MODELS.md:190-223`, `docs/WEB_CONSOLE_UPGRADE_BRIEF.md:109`.
- **Follow-Up Requirements:** Add `abstain: true` when adapter/model fails rather than silent null details.

## DEC-011: TerraFlow Filtered Edition + Token Gateway (`gateway.mjs`)
- **Status:** `APPROVED` *(with critical security & packaging defects requiring remediation)*
- **Reasoning:** Software products consume filtered subsets of ACO (`editions/<name>/edition.json`) without forking Core; remote APIs pass through a bearer-authenticated gateway enforcing capability allowlists.
- **Affected Components:** `editions/terraflow/edition.json`, `tools/edition/{build-edition.ps1,start-edition.ps1,gateway.mjs}`.
- **Consequences:** Exposing unauthenticated `listing.feedback` write capability, zipping `data/gateway-token`, missing model/LoRA packaging, post-auth `127.0.0.1` rate-limit collapse, and zero in-Core Edition boundary enforcement violate safety and isolation goals.
- **Historical Evidence:** Commits `ca88aa8`, `ae3c004`, `d78b8e1`, `dist/editions/terraflow/`.
- **Follow-Up Requirements:** Fix zip secret leak, rate-limit/forwarded-IP handling, Edition `language_model` + LoRA packaging, and Core-side Edition identity/data-root boundary.

## DEC-012: In-Process SQLite / C-Compiled Dependencies vs Pure-Rust Storage Engine
- **Status:** `UNRESOLVED` *(Machine C-Toolchain Blocker Confirmed)*
- **Reasoning:** Build host lacks a C compiler and `rust-mingw`'s `dlltool` fails to build import libraries (`docs/TOOLS_AND_EXPERTS.md:125-129`, `experts-src/db-tool/src/main.rs:9-10`). Historical audit (`docs/REAL_ESTATE_AUDIT_AR.md:45,492`) proposed SQLite inside `real-estate`, while `config/aurioun.json` and `Cargo.lock` keep zero C crates.
- **Affected Components:** `core/src/memory.rs`, `experts-src/real-estate`, `experts-src/db-tool`, `Cargo.toml`.
- **Consequences:** Adding `rusqlite`/C crates immediately breaks compilation in this environment unless the user installs a working C toolchain (`x86_64-pc-windows-gnu` GCC/MinGW or MSVC Build Tools) OR adopts pure-Rust storage (atomic binary/JSONL WAL + pure-Rust crate, or external `sqlite3.exe`/`psql.exe` CLI via ACP).
- **Historical Evidence:** `docs/TOOLS_AND_EXPERTS.md:125-129`, `STATUS.md:72-73`, `docs/REAL_ESTATE_AUDIT_AR.md:45,492`.
- **Follow-Up Requirements:** **Requires User Approval under Section 15.** Phase 5 can harden & scope `FileMemory` (pure Rust, atomic, zero new major/C deps, multi-tier Shared Context vs per-expert isolated directories + eval separation) cleanly now, while flagging SQLite vs pure-Rust embedded DB (`redb`/`fjall`) vs external CLI for final decision.

## DEC-013: Governed Hybrid Memory Architecture (Tier A Shared / Tier B Expert-Owned / Tier C Eval)
- **Status:** `PROPOSED` *(Ready for Constitution alignment of infrastructure; storage engine bound to `DEC-012`)*
- **Reasoning:** Current single flat `data/memory.jsonl` mixes user context, cross-domain search (`property.search` calling global `core.recall`), unpermissioned domain feedback (`real-estate` writing `data/feedback/`), and raw PII.
- **Affected Components:** `core/src/memory.rs`, `core/src/permissions.rs`, `core/src/engine.rs`, `core/src/api.rs`, `experts-src/real-estate`, `training/learn_from_feedback.py`.
- **Consequences:** Requires explicit scoping tags (`edition`, `tenant`, `user`, `session`, `domain`), caller ACLs on `core.*`, per-expert isolated data folders, compaction/deletion APIs, and strict isolation of `eval/`/`training/` data from runtime execution.
- **Historical Evidence:** Mission Section 2.5, `STATUS.md:151-152`, `docs/REAL_ESTATE_AUDIT_AR.md`.
- **Follow-Up Requirements:** Implement non-breaking scope/ACL/crash-safe `FileMemory` & per-expert directory isolation cleanly in Phase 5; escalate schema/storage migrations that remove existing functionality or introduce major deps.

## DEC-014: Tool (`desktop`, `exec`) vs Expert Classification & Free-Text Routing Rule
- **Status:** `UNRESOLVED` *(Conflict between `docs/TOOLS_AND_EXPERTS.md` & `core/src/manifest.rs:294`)*
- **Reasoning:** `manifest.rs:294-296` forbids `kind == "tool"` capabilities from having `routing`, which forced `desktop` and `exec` to declare `"kind": "expert"` in their manifests despite being stateless OS tools (contradicting `docs/TOOLS_AND_EXPERTS.md:16,115`).
- **Affected Components:** `core/src/manifest.rs`, `experts/desktop/1.0.0/component.json`, `experts/exec/1.0.0/component.json`, `experts/telegram-pc/1.0.0/component.json`, `spec/component.schema.json`, `core/src/understand.rs`.
- **Consequences:** Either allow explicit high-privilege `"tool"` routing (or distinct `"system-tool"` / channel `"integration"` kinds) behind mandatory Core approval/dispatcher rules, or keep only `"expert"` routable and mediate system actions through explicit Core intent/agent dispatchers.
- **Historical Evidence:** `core/src/manifest.rs:294-296`, `docs/TOOLS_AND_EXPERTS.md:16,115`, `experts/{desktop,exec,telegram-pc}/1.0.0/component.json`.
- **Follow-Up Requirements:** **Present Decision (`DEC-014`) to User**; meanwhile keep runtime safety approvals & permission gates strict regardless of `kind` label!

## DEC-015: Branch Reconciliation & Disposition of `core/src/actions.rs` (`main`), `exec:shell.script`, and `listing-rules 2.7.0` (`wt-area`)
- **Status:** `UNRESOLVED`
- **Reasoning:** Workspace `HEAD` (`d78b8e1` on `aurioun/tools-experts-lora`) has 49 uncommitted items; `main` (`174261d`) includes `core/src/actions.rs` (which embeds Office XML + PowerShell generation inside Core—violating Constitution Section 2) and lacks `d78b8e1`'s gateway updates; `exec/1.0.0/component.json` declares `shell.script` absent from `exec-tool/src/main.rs`; `wt-area` (`90ada5c`) holds uncommitted `listing-rules 2.7.0` matching `dist/editions/terraflow`. Furthermore `config/aurioun.json` currently enables `exec`, `desktop`, and `net` despite D7/D9 security decisions (`exec.enabled = false`).
- **Affected Components:** Git branches (`main`, `aurioun/tools-experts-lora`, `feat/pc-actions`, `fix/built-plus-courtyard`), `core/src/actions.rs`, `exec-tool`, `listing-rules-native`, `config/aurioun.json`.
- **Consequences:** Silently deleting `listing-rules 2.7.0` or merging/dropping `actions.rs` / `shell.script` without approval would either discard user work or violate architectural boundaries / public capability contracts.
- **Historical Evidence:** `git branch -vv`, `git log --all`, `git show 174261d:core/src/actions.rs`, `wt-area` status, `docs/REAL_ESTATE_AUDIT_AR.md:53-64,498`.
- **Follow-Up Requirements:** **Backup uncommitted state first (`Rule 15`), keep `core/src/actions.rs` OUT of Core**, and present explicit disposition of `shell.script` vs `exec-tool`, `2.7.0` port from `wt-area`, `config/aurioun.json` defaults, and git branch merge order to user for approval.

## DEC-016: Classifier `2.1.1` vs `2.0.0` Rollback (`D3`), `RE-Gold-v1`, Retrieval Replacement & Multi-Dimensional Schema (`D2`)
- **Status:** `UNRESOLVED` / `PROPOSED`
- **Reasoning:** `REAL_ESTATE_AUDIT_AR.md` D3 proposed reverting `listing-classifier` ACTIVE from `2.1.1` to `2.0.0`, yet Nov 24 conflict resolution (`f344915`) instead kept `2.1.1` and declared its RE-Gold v0 accuracies; classifier retraining on new lexicon labels (`سومي فيني`, `بلاطفورم`), `text-encoder` replacement (`e5-small` vs MiniLM for Darija `R@1 = 0.154`), `RE-Gold-v1` (300–500 real customer texts), and `RE-Inventory` remain unbuilt/unapproved proposals.
- **Affected Components:** `experts/listing-classifier`, `experts/text-encoder`, `experts/real-estate`, `training/`, `eval/`.
- **Consequences:** Code alignment can enforce honest schemas, conflict handling, and clean interfaces immediately, while model retraining & encoder weights require offline datasets & user sign-off.
- **Historical Evidence:** `docs/REAL_ESTATE_AUDIT_AR.md:331-505`, `docs/STATUS_REPORT_2026-11-24_AR.md:125-193`.
- **Follow-Up Requirements:** Preserve working classifiers/encoders cleanly, align schemas & evaluation harnesses, and defer heavy retraining/new model weights until user approval & clean datasets exist.

## DEC-017: External `MCP` / HTTP API Authentication Model & Loopback Hardening
- **Status:** `PROPOSED` *(Core localhost hardening `APPROVED` under Security Section 12; Breaking public API auth enforcement flagged under Section 15)*
- **Reasoning:** Core `127.0.0.1:7311` has zero auth (allowing any local process/SSRF/malicious app to install components or approve writes), while Edition `gateway.mjs` uses one shared bearer token with post-auth `remoteAddress` throttling. Adding mandatory bearer tokens on `127.0.0.1:7311` could break existing unauthenticated local scripts (`eval/run.py`, `system_bench.py`, `web/index.html`, OpenCode) unless opt-in/session-cookie/local-token compatibility is staged carefully.
- **Affected Components:** `core/src/api.rs`, `core/web/index.html`, `tools/edition/gateway.mjs`, `eval/run.py`, `tools/bench/system_bench.py`.
- **Consequences:** Server-side credential redaction, `/files/` fix, `{id}` traversal fix, header bounds, and optional API bearer token (`AURIOUN_API_TOKEN` / config `api_token` + opt-in protection for mutating/admin routes) can be hardened cleanly with backward compatibility, while hard mandatory local token enforcement hits `Change public contracts` / `Alter security boundaries` review.
- **Historical Evidence:** `STATUS.md:135`, `MANAGEMENT_API.md:3,53`, `core/src/api.rs:30,156-173`, `tools/edition/gateway.mjs`.
- **Follow-Up Requirements:** Implement non-breaking critical path/SSRF/config-redaction/header/gateway fixes immediately in Phase 5; present breaking local auth modes clearly in Decision Gate.
