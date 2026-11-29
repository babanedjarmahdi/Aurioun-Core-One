# ACO Migration & Upgrade Guide

---

## 1. Configuration & Edition Compatibility

- **`config/aurioun.json` (Backward Compatible):** New optional top-level key `"edition"` defaults to `"universal"`. All existing `"universal"` configs continue loading identically without edits.
- **Edition Overlays (`editions/<name>/edition.json`):** `build-edition.ps1` now injects `edition` into generated `config/aurioun.json` if omitted. `editions/terraflow/edition.json` sets `"edition": "terraflow"` and `"language_model": {"model": "auto", "fallback": false}`.

---

## 2. Memory, Feedback & Data Paths

- **Tier A Memory Store (`memory.jsonl`):**
  - Default `"universal"` continues using `<data_dir>/memory.jsonl`; legacy lines lacking `tier`/`edition`/`user_id`/`session_id` default automatically to `tier: "shared"`, `edition: "universal"`.
  - Custom editions (`edition != "universal"`) isolate notes automatically into `<data_dir>/editions/<edition>/memory.jsonl`.
  - Pass explicit scope params (`user_id`, `session_id`, `tenant_id`, `domain`, `tier`) on `/v1/memory` or `Engine::remember_scoped` / `recall_scoped`.
- **Expert Feedback (`experts/real-estate`):** `real-estate:listing.feedback` now writes to `<expert_data>/feedback.jsonl` (`data/experts/real-estate/feedback.jsonl`) when `expert_data` is granted; `training/learn_from_feedback.py` scans both the new `experts/real-estate/feedback.jsonl` location and legacy `feedback/listing-corrections.jsonl`.
- **Desktop Screenshots:** Captured images under `desktop.screenshot` now respect `fs_write` (falling back to `<data_dir>/files/screens`) rather than writing to `%USERPROFILE%\Pictures\Screenshots`.

---

## 3. Component & Build Workflow Changes

- **Release Binary Deployment ([`build.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core One/build.ps1)):** Default runs copy compiled binaries **only** into each component's `ACTIVE` version folder, keeping inactive rollback folders immutable. Pass `-AllVersions` only when intentionally updating non-active versions.
- **High-Risk Approvals (`desktop`, `exec`):** Mutating desktop/exec actions now emit `needs_approval: true` plans when `permissions.approval == "required"`. Interactive approvals require either user API/CLI (`aurioun approve <id>`) or a component listed in `permissions.approvers`.
- **Core Capability ACLs (`core_capability`):** Ensure `permissions.approvers` includes `"telegram-pc"` if `telegram-pc` must call `core.approvals`, `core.events`, `core.approve`, `core.reject`, or write `shared` memory notes.
