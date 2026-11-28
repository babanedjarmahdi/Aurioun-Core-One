# Aurioun Core One (ACO) Architectural Constitution (Phase 3)

**Authority:** Canonical architectural specification for aligning Aurioun Core One (ACO) based on approved project decisions, protocol invariants, and system mission constraints.  
**Rule of Precedence:** Where existing code violates this Constitution without a recorded exception in [ACO_DECISION_REGISTER.md](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_DECISION_REGISTER.md), the code is defective and must be aligned incrementally with verification.

---

## 1. Architectural Philosophy

Aurioun Core One is a **local-first, CPU-capable, modular AI orchestration engine**:
- **Determinism First:** Deterministic parsers, exact calculations, rule engines, lexicons, and schema checks handle everything solvable deterministically before invoking probabilistic models.
- **Explicit Honesty & Abstention:** Every answer discloses agreement, resolved accuracy margins, unresolved conflicts (`null`), uncertainty, partial failures, unverified fallback text (`verified: false`), or explicit abstention (`abstained`). No component or Core path silently fabricates values.
- **Preservation Over Rewrite:** ACO preserves its compact native Rust Core (`serde`, `serde_json`, `regex`), pure-Rust SIMD Expert kernels (`aurioun-kernels`), out-of-process stdio ACP v1 isolation, Windows Job Objects, and versioned rollback structure.

## 2. Core Responsibilities and Boundaries ("Core as the Maestro")

**Core (`aurioun-core`) owns system-level coordination:**
- Generic request normalization, language detection (`ar`/`fr`/`en`/`mixed`), deterministic arithmetic/comparisons (`logic`), and system-level intent classification (`capabilities`, `remember`, `recall`, `calculate`, `instruct`, capability routing, `unknown`).
- Registry scanning (`experts/`), manifest validation, compatibility checking, dynamic capability routing (`keywords`, `examples` embeddings, `patterns`, `intents`, `exclusive`, `fallback`), multi-step DAG decomposition/execution, output flattening/reconciliation (`orchestrator`), and abstention/conflict reporting.
- Process supervision (`supervisor`, `osproc`), permission enforcement (`permissions`), approval workflows, event bus (`runtime`), scoped shared context orchestration (`memory`), local catalog/runtime tooling (`models`, `hw`), and frontends (`api`, `mcp`, `openai`, CLI).

**Core strictly does NOT own:**
- Domain vocabulary, domain regexes (e.g., phone numbers, real-estate metrics, order cues), domain sentinel values (`"non_specifie"`), domain result shapes (`looking_for`, `orders`, `dzd_per_m2`), or domain-specific UI tables/prompts.
- In-process ML inference runtimes or domain persistence logic (those belong to independent ACP components).
- Benchmark/training repository orchestration inside the production request API (evaluation suites must never bypass runtime boundaries).

## 3. Domain Sovereignty

Every domain is embodied by one or more independent Experts (e.g., `real-estate`, `listing-rules`, `listing-classifier`, `commerce`, future Finance/Engineering Experts):
- Experts exclusively own their domain rules, vocabularies, models, lexicons, workflows, internal reasoning, confidence calibration, domain abstention thresholds, and domain memory.
- Experts must be independently testable, replaceable, upgradeable, and disableable without editing Core Rust code—provided their manifest (`component.json`) and ACP schemas remain compatible.
- Cross-expert shared functionality is invoked explicitly over ACP capability contracts mediated by Core (`Core::call`), never via hidden crate-internal backdoors or shared global files.

## 4. Independent Component Architecture

- Every capability provider executes as an independent OS process communicating via ACP v1 (`stdin`/`stdout` JSON lines; `stderr` logs only).
- Components declare explicit `id`, `version`, `kind`, `capabilities`, `dependencies`, `permissions`, `memory`, `health`, `errors`, and `routing` metadata in `component.json`.
- Component failures (panics, hangs, OOM, bad output) are strictly isolated inside process boundaries; Core keeps serving healthy components and triggers bounded restart + circuit breakers (`CIRCUIT_COOLDOWN`).
- Historical version directories (`experts/<id>/<version>/`) are **immutable once installed**; builds must never overwrite inactive rollback binaries.

## 5. ACP v1 Requirements

ACO preserves ACP v1 wire compatibility:
1. **Transport:** One UTF-8 JSON object per newline on `stdin`/`stdout`; `stderr` unparsed logging.
2. **Core Operations:** Every component implements `hello`, `health`, `load`, `unload`, `invoke`, `shutdown`.
3. **Protocol Negotiation:** `hello` returns `protocol: 1`, `component`, `version`, and `capabilities`. Core must reject mismatched identity or unsupported `protocol != 1` as `INCOMPATIBLE`.
4. **Lazy Loading Guarantee:** `hello` and failed capability lookups (`UNKNOWN_CAPABILITY`) must NOT load models or heavy state; `health` reports `loaded: false` prior to `load`/`invoke` and after `unload`.
5. **Capability Validation Order:** Validate `op`, JSON shape, capability existence (`UNKNOWN_CAPABILITY`), and `input_schema` (`INVALID_INPUT`) before triggering side-effecting/heavy `load()`.
6. **Backward-Compatible Bidirectional Extensions (ACP v1.x):**
   - Component-to-Core nested requests: `{"call": <u64>, "capability": "...", "input": {...}}` with Core response `{"call": <u64>, "ok": ..., ...}`, preserving caller identity, depth (`<= MAX_CALL_DEPTH`), active call-chain cycle rejection, and full error codes.
   - Asynchronous push events: `{"event": {"type": "...", "data": {...}}}` written over stdout, validated/parsed as structured JSON (not fragile prefix matching).
7. **Error Transparency:** Components return canonical ACP error codes (`BAD_REQUEST`, `UNKNOWN_CAPABILITY`, `INVALID_INPUT`, `NOT_READY`, `INTERNAL`) instead of fabricated answers.

## 6. Component Contracts & Behavioral Taxonomy

Manifest schemas (`spec/component.schema.json`) and Core parser (`core/src/manifest.rs`) must stay strictly synchronized:
- **`expert`:** Domain intelligence, specialized ML/rules, or domain workflows; allowed free-text `routing` and optional `accuracy`.
- **`tool`:** Deterministic, domain-agnostic utility (`fs`, `web`, `db`, `reason`, `tools`, and future reclassified system utilities `desktop`, `exec` if/when tool-routing policy is ratified). Tools do not hold ML models or domain vocabularies.
- **`language-model` / `inference-engine`:** Modular model runner (`llm-local`).
- **`memory-provider` / `knowledge-provider`:** Specialized scoped storage/retrieval providers when externalized cleanly via ACP.
- **Explicit Dependency Declaration:** Any component relying on `core.call("cap")` must list required capabilities/components in `dependencies.components` (distinguishing required vs optional) and degrade/abstain gracefully if absent.

## 7. Lifecycle States

Core and components must accurately track and expose **distinct lifecycle states**:
1. **`Installed` (On Disk):** Version directory valid in `experts/<id>/<version>/`, selected via `ACTIVE`, not disabled via `DISABLED`.
2. **`StartedIdle` (Process Alive, Unloaded):** Spawned for ACP handshake (`hello` passed, `loaded: false`).
3. **`Loaded` (Initialized Ready):** Models/resources loaded in memory (`load` or prior `invoke` completed, `loaded: true`, awaiting work).
4. **`Active` (In-Flight Execution):** Currently executing one or more `invoke` operations.
5. **Lifecycle Orchestration Rules:**
   - Core may send ACP `unload` (to reclaim model weights cleanly while retaining warm/cheap idle processes where beneficial) and must send `shutdown` + tree kill when terminating processes cleanly.
   - Core must track actual `Loaded`/`Active`/`StartedIdle` states without blocking status observers on held per-component execution mutexes (`status()` must be lock-free / `try_lock`).
   - `preload` checks compatibility, permissions, budget, and circuit breaker, and terminates half-failed processes on `load` error.
   - `diagnose` restores prior running/persistent state rather than tearing down active daemons.
   - `persistent: true` components start deterministically when enabled & permission-granted, and tolerate non-cancellable clean shutdown without leaking polling threads across `unload`.

## 8. Hybrid Memory Requirements

ACO organizes persistent intelligence into **three logically and physically governed tiers**:
- **Tier A — Shared Context Memory (Core-Managed):** User context, session context, task state, cross-expert shared facts, and short-term coordination notes (`memory_remember` / `memory_recall`).
- **Tier B — Expert-Owned Domain Memory (Expert-Managed):** Domain inventories, domain lexicons/entities, structured domain history (e.g., future Real Estate property listings, Commerce catalog/stock ledger). Private per domain/expert.
- **Tier C — Evaluation & Learning Records (Separated Governance Tier):** Feedback logs (`listing-corrections`), blind evaluation sets, evaluation run results, model training corpora, and metrics. Strictly isolated from production inference state and PII-scrubbed prior to training export.

## 9. Memory Ownership and Access Policies

Governance follows an explicit **Governed Hybrid Model** (subject to unresolved SQLite vs pure-Rust backend choice in the Decision Register):
- **Ownership:** Core owns Tier A (`Shared Context`) and system governance logs (`audit.jsonl`, `events.jsonl`, `approvals/`); each Expert owns its Tier B isolated namespace (`<data>/experts/<id>/...`); evaluation/training tooling owns Tier C outside live request mutation.
- **Isolation Boundaries:** Records carry explicit `tenant_id`, `edition`, `user_id`, `session_id`, and `owner_domain`/`component` scope metadata. No automatic un-scoped cross-expert or cross-user retrieval is permitted (`property.search` may not dump private notes across unrelated domains without explicit user/shared scope).
- **Access & Auditing:** Core mediates cross-tier/Shared Memory calls via caller ACLs; all writes, deletes, compactions, and cross-domain reads emit structured audit records.
- **Crash Safety:** All persistent metadata/indexes use temp-file + atomic rename (`write_atomic`), UTF-8-tolerant torn-tail recovery, trailing-newline guards, and cross-process locking or single-writer ownership.

## 10. Editions Architecture

- An **Edition** (e.g., `universal`, `terraflow`, future `finance`/`engineering`) is a declarative profile (`editions/<name>/edition.json`), NOT a source code fork.
- Each Edition strictly defines: allowed/pinned components, excluded components, configuration & permission boundaries, Edition-specific model/LoRA requirements, Edition-isolated `data/` directory, and exposed gateway allowlist (read vs approved write).
- Core and Edition packagers must enforce Edition boundaries cleanly: missing excluded capabilities abstain/report unavailable cleanly; `build-edition` must never leak runtime tokens/secrets into redistributable archives (`-Zip`), nor allow silent version drift from repository `ACTIVE` state.

## 11. Model and LLM Independence

- LLMs are interchangeable capability providers (`kind: "language-model"`, `text.generate`), never Core orchestration brains.
- Provider selection, model catalog (`config/models.json`), LoRA adapters, and local inference engines (`llama.cpp`, optional future Ollama ACP adapter) remain cleanly abstracted behind ACP contracts and configuration.
- Deterministic tasks (arithmetic, regex rules, schema checks, permission gating, stock allocation math) stay deterministic; LLM generation fallback stays tagged `verified: false`.
- **Non-Negotiable Separation from Development Agent:** **Gemini 4 Hydrogen** is solely the external software engineering agent executing this mission. Zero runtime dependencies, providers, prompts, endpoints, or special-case logic for Gemini 4 Hydrogen may be introduced into ACO.

## 12. Security and Permissions

- **Fail-Closed Least Privilege:** Default permissions deny filesystem writes outside explicit `fs_write` roots, deny network (`net.enabled: false`), deny database access (`db.enabled: false`), deny desktop automation (`desktop.enabled: false`), and deny shell execution (`exec.enabled: false`). No component receives `data_dir` or `backups_dir` unless authorized; per-component storage is strictly scoped to `<data>/experts/<id>/`.
- **Mandatory Approval & Non-Bypassable Enforcement:** High-risk actions (`fs.write`, `fs.edit`, `db` write, `api.call` non-GET, `shell.run`, `system.kill`, high-impact `desktop.*` / `system.power`) require explicit approval (`store_pending` + `_approved` stripped by Core from ALL non-approved entrypoints, including `delegate`/`run_route` and `invoke.request`).
- **Channel & Gateway Hardening:**
  - `invoke.request` never assumes `from = None` (system user).
  - HTTP `/files/` strictly validates single-decoded relative paths inside an existing canonicalized directory.
  - `GET /v1/config` redacts credentials/URIs server-side.
  - External gateways authenticate every caller, rate-limit before heavy/auth acceptance cleanly across proxy IPs, validate tenant/edition context, and expose allowlisted endpoints only.
  - Tools enforce OS-injection defenses (`psql` meta-command rejection, SSRF redirect inspection + private-IP hardening, canonical symlink checks, ZIP size limits).

## 13. Error Handling

- Every failure maps to deterministic ACP/Core error codes (`BAD_REQUEST`, `UNKNOWN_CAPABILITY`, `INVALID_INPUT`, `NOT_READY`, `TIMEOUT`, `CRASHED`, `UNAVAILABLE`, `RESOURCE_EXHAUSTED`, `INCOMPATIBLE`, `INTERNAL`).
- No silent fallback to guessed predictions, silent swallowing of permission denials, or silent truncation of errors.
- Conflicting Expert outputs remain `conflict` unless declared measured accuracy margin `>= RESOLVE_MARGIN` (`0.05`) covers every disagreeing candidate; failed Experts alongside surviving ones report `partial`.

## 14. Concurrency

- **Deadlock Freedom:** Strict lock hierarchy (`Gate` permit -> `admission` -> per-slot lock; observation `status()` non-blocking; no blocking lock held across nested ACP IPC calls back to caller or across recursive `A -> B -> A` chains).
- **Explicit Call-Chain Cycle Guard:** Propagate call stack (`Vec<String>`) across nested ACP `call` and `core.ask` transitions; reject any cycle immediately before waiting on locks.
- **`concurrency` Honesty:** Either implement genuine multiplexed request-ID routing when `manifest.concurrency > 1` or enforce `1` transparently until multiplexing exists.
- **Process Concurrency Safety:** Cross-process locks / atomic replacement for shared files (`memory.jsonl`, `approvals/*.json`, `routing-index.json`).

## 15. Resource Constraints

- Target baseline spans desktop workstations down to legacy 2-core AVX-only `4 GB` RAM laptops (qualification strictly gated on actual measurements—zero synthetic hardware claims without running benchmarks).
- Binaries compile to baseline `x86-64` (SSE2) with runtime CPUID dispatch (`SSE2`, `AVX`, `AVX2+FMA`).
- Resource scheduling tracks both manifest declarations and live child-tree RSS; `admit()` never blocks all unrelated startups forever behind non-evictable persistent slots and refuses spawns cleanly when `RESOURCE_EXHAUSTED` applies.
- Non-Windows `osproc.rs` must enforce process-group cleanup (`setpgid`/`killpg`) rather than leaking grandchildren.

## 16. Versioning

- ACP protocol version (`1`) checked strictly on `hello`.
- Manifests enforce `major.minor.patch`; side-by-side directories with atomic `ACTIVE` + `HISTORY` swaps provide deterministic upgrade & rollback.
- Rollback version binaries/models must remain immutable once installed (`build.ps1` updates matching build targets cleanly without mutating distinct historical versions).

## 17. Architectural Change Governance

Every non-trivial architectural change must:
1. Reference a baseline/compliance gap ID and recorded Decision Register ID.
2. Preserve ACP v1 compatibility, Core-vs-Expert boundaries, and security invariants.
3. Require explicit user approval BEFORE implementation whenever it alters an architectural principle, breaks ACP v1, adds a major/C-toolchain dependency, changes public contracts, removes functionality, requires irreversible migration, significantly increases resource demand, or weakens/alters security boundaries.
4. Accompany implementation with unit + real integration tests, regression verification, and synchronized documentation.
