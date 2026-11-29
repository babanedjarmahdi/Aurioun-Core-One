# Aurioun Core One (ACO) Engineering Documentation Index

**Master Engineering Handover:** [`ACO_FINAL_ENGINEERING_REPORT.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/final/ACO_FINAL_ENGINEERING_REPORT.md)

---

## 1. Architecture & Specifications (`docs/architecture/`)
- [`ACO_ARCHITECTURAL_CONSTITUTION.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_ARCHITECTURAL_CONSTITUTION.md) — Canonical architectural principles & boundaries
- [`ACO_TARGET_ARCHITECTURE.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_TARGET_ARCHITECTURE.md) — Core ("Maestro") vs component topology & domain isolation
- [`ACO_COMPONENT_CONTRACT_SPEC.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_COMPONENT_CONTRACT_SPEC.md) — ACP v1 protocol invariants & manifest dependency contracts
- [`ACO_MEMORY_ARCHITECTURE.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_MEMORY_ARCHITECTURE.md) — Hybrid 3-tier memory (`Shared` / `Domain` / `Eval`), crash safety & scoping
- [`ACO_SECURITY_MODEL.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_SECURITY_MODEL.md) — HTTP/path containment, approval chains, sandboxing & Edition gateway
- [`ACO_LIFECYCLE_AND_RESOURCE_MODEL.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_LIFECYCLE_AND_RESOURCE_MODEL.md) — Component states, soft `unload`, admission, deadlock elimination & Job Objects
- [`ACO_EDITION_AND_DEPLOYMENT_SPEC.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_EDITION_AND_DEPLOYMENT_SPEC.md) — Edition boundaries & TerraFlow profile packaging
- [`ACO_DECISION_REGISTER.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_DECISION_REGISTER.md) — Phase 3 Decision Register (`DEC-001`..`DEC-017`)

---

## 2. Audits & Baseline Discovery (`docs/audit/`)
- [`ACO_BASELINE_REPORT.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/audit/ACO_BASELINE_REPORT.md) — Pre-alignment Phase 1 baseline across Core & 15 components
- [`ACO_ARCHITECTURE_COMPLIANCE_MATRIX.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/audit/ACO_ARCHITECTURE_COMPLIANCE_MATRIX.md) — Pre-alignment compliance scoring across 18 principles
- [`ACO_GAP_ANALYSIS.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/audit/ACO_GAP_ANALYSIS.md) — Evidence-classified architectural defects & gaps

---

## 3. Implementation Tracking & Migration (`docs/implementation/`)
- [`ACO_IMPLEMENTATION_ROADMAP.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/implementation/ACO_IMPLEMENTATION_ROADMAP.md) — Dependency-ordered remediation roadmap (`T0.0`..`T7.3`) & gates `TG-1..TG-5`
- [`ACO_PROGRESS_LOG.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/implementation/ACO_PROGRESS_LOG.md) — Verified task ledger across Phases 1–8
- [`ACO_CHANGELOG.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/implementation/ACO_CHANGELOG.md) — File-level alignment changes
- [`ACO_MIGRATION_GUIDE.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/implementation/ACO_MIGRATION_GUIDE.md) — Config, scoped memory, approvals, feedback paths & build changes
- [`ACO_DECISION_REGISTER.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/implementation/ACO_DECISION_REGISTER.md) — Post-Phase 7 decision status matrix (`DEC-001`..`DEC-017`)

---

## 4. Testing & Performance (`docs/testing/`)
- [`ACO_TEST_STRATEGY.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/testing/ACO_TEST_STRATEGY.md) — Multi-layer test methodology & explicit exclusions
- [`ACO_TEST_RESULTS.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/testing/ACO_TEST_RESULTS.md) — Post-final-edit test counts (`233` Rust + `21` Node + `15/15` ACP)
- [`ACO_REGRESSION_REPORT.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/testing/ACO_REGRESSION_REPORT.md) — Zero-delta eval accuracy parity (`full-2026-11-24` vs `alignment-verify`)
- [`ACO_PERFORMANCE_REPORT.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/testing/ACO_PERFORMANCE_REPORT.md) — System benchmark (`system_bench.py`), ACP RSS/latency & Machine A/B caveats

---

## 5. Operations & Final Handover (`docs/operations/`, `docs/final/`)
- [`ACO_RUNBOOK.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/operations/ACO_RUNBOOK.md) — Build, health check, conformance, memory compaction & edition commands
- [`ACO_TROUBLESHOOTING.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/operations/ACO_TROUBLESHOOTING.md) — Common errors (`RESOURCE_EXHAUSTED`, `NOT_READY`, `disabled`, ACL denials)
- [`ACO_RELEASE_CHECKLIST.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/operations/ACO_RELEASE_CHECKLIST.md) — Verified automated gates & pre-ship human gates
- [`ACO_FINAL_ENGINEERING_REPORT.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/final/ACO_FINAL_ENGINEERING_REPORT.md) — Executive summary, verified evidence & next steps

---

## 6. Project Reference Guides & Wire Specs
- Wire & Schema: [`spec/PROTOCOL.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/spec/PROTOCOL.md), [`spec/component.schema.json`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/spec/component.schema.json)
- Reference Guides: [`ARCHITECTURE.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/ARCHITECTURE.md), [`CONFIGURATION.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/CONFIGURATION.md), [`MANAGEMENT_API.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/MANAGEMENT_API.md), [`TOOLS_AND_EXPERTS.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/TOOLS_AND_EXPERTS.md), [`EXPERT_GUIDE.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/EXPERT_GUIDE.md), [`ROUTING.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/ROUTING.md), [`LANGUAGE_MODELS.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/LANGUAGE_MODELS.md), [`INTEGRATIONS.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/INTEGRATIONS.md), [`COMPATIBILITY.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/COMPATIBILITY.md), [`BENCHMARKS.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/BENCHMARKS.md)
