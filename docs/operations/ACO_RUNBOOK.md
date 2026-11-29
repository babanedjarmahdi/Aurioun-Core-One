# ACO Operational Runbook

**Binary:** `target\release\aurioun.exe`  
**Service Endpoint:** `http://127.0.0.1:7311` (`7312` for TerraFlow edition)

---

## 1. Routine Build & Health Verification

1. **Full Release Build & Test Verification:**
   ```powershell
   powershell -ExecutionPolicy Bypass -File build.ps1
   ```
   Copies freshly compiled release `.exe` binaries ONLY into each component's `ACTIVE` version folder (use `-AllVersions` only when intentionally updating non-active directories).
2. **Component Health & Manifest Check (`diagnose`):**
   ```powershell
   target\release\aurioun.exe diagnose
   ```
   Starts and loads all usable components, preserves already-running persistent components, and prints per-component health (`db` / `telegram-pc` require `permissions.db.enabled` / `bot_token` when enabled).
3. **Conformance Verification Across Active Components:**
   ```powershell
   .\.venv-experts\Scripts\python.exe tools\conformance\acp_check.py experts\<id>\<active> --python .\.venv-experts\Scripts\python.exe
   ```

---

## 2. Managing Memory & Feedback

- **Scoped Memory API:** Pass `user_id`, `session_id`, `tenant_id`, `domain`, or `tier` (`"shared"` / `"domain"`) to `POST /v1/memory` and `GET /v1/memory?...`. (`"eval"` tier is blocked on runtime API.)
- **Memory Deletion & Compaction:**
  - `DELETE /v1/memory/{id}` appends a crash-safe tombstone.
  - `POST /v1/memory/compact` writes `.jsonl.bak` + `.jsonl.tmp` (`sync_all()`) and replaces `memory.jsonl` atomically.
- **Real-Estate Feedback Pipeline:** Corrections written by `listing.feedback` land in `<data>/experts/real-estate/feedback.jsonl`. Aggregate them for offline review via:
  ```powershell
  .\.venv-experts\Scripts\python.exe training\learn_from_feedback.py
  ```

---

## 3. Managing Editions & Gateway

- **Build TerraFlow Edition & Redistributable Archive:**
  ```powershell
  powershell -ExecutionPolicy Bypass -File tools\edition\build-edition.ps1 -Edition terraflow -Zip
  ```
  Preserves existing `dist\editions\terraflow\data\` state locally while omitting `data/` (`gateway-token`, logs) from `dist\aurioun-terraflow.zip`.
- **Rotate Gateway Token:** Remove or overwrite token via `node tools\edition\gateway.mjs --new-token`.
- **Offline LLM Placement (`net.enabled: false`):** Copy verified GGUF weights and `active.json` / llama.cpp runtime files into `dist\editions\terraflow\data\models\`.
