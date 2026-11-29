# ACO Security & Containment Model

**Modules:** [`core/src/api.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/api.rs), [`core/src/permissions.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/permissions.rs), [`core/src/runtime.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/runtime.rs), [`core/src/registry.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/registry.rs), [`tools/edition/gateway.mjs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/tools/edition/gateway.mjs), component crates under `experts-src/`

---

## 1. Core Boundary & Privilege Hardening

1. **HTTP Surface (`core/src/api.rs`):** Enforces loopback `Host`, strict `Origin`, JSON `Content-Type`, bounded header/request line sizes (`MAX_REQUEST_LINE`, `MAX_HEADER_BYTES`), traversal-safe `resolve_safe_file()` returning `404` when `data/files` is absent or for rooted/double-decoded/drive-colon paths, `valid_entry_id()` blocking `{id}` path escapes, `.`/`..` rejection on eval result labels, and redacted `permissions.db.connections` passwords (`permissions::redact_connection`) in `GET /v1/config`. *(Mandatory loopback API auth remains gated under `TG-4`.)*
2. **Approval Chain & Atomic State (`core/src/permissions.rs`, `runtime.rs`):**
   - `_approved` is stripped from all non-approval calls (`Engine::run_route` now delegates directly through `runtime::run`).
   - `take_pending()` uses `PENDING_LOCK` + `atomic_write()` so concurrent approvals succeed at most once.
   - `invoke.request` events set `from = Some(&source)` / `provider = Some(&source)` and reject/audit attempts to invoke `core.*`.
   - `core_capability` restricts `core.approvals`, `core.events`, `core.approve`, `core.reject` to `None` (user) or configured `permissions.approvers`, and isolates Tier A/B/C memory writes/reads with audit events (`*.denied` in `data/audit.jsonl`).
3. **Scoped Grants:** `permissions::grant_for` grants `data` only when `!manifest.permissions.is_empty()`, `backups` only when `"fs.write"` is declared, and `expert_data` (`<data>/experts/<id>`) only to `"expert"` kinds.

---

## 2. Component Sandboxing & Edition Gateway Controls

- **`acp::Grant` & `fs-tool`:** Normalized `clean()` handling `\\?\UNC\server\share`, dangling-symlink rejection (`symlink_metadata`) inside `Grant::inside`, non-following `walk()` across symlinks/junctions, and atomic watch writes.
- **`db-tool`:** Lexical SQL/comment/string scanner rejecting PostgreSQL meta-commands (`\!`, `\i`, `\o`), writable CTEs (`WITH ... DELETE/UPDATE/INSERT`), and single-pass `$n` literal-safe bind substitution.
- **`web-tool`:** Disables `curl -L`, resolves redirects manually up to `5` hops validating `net.hosts` + private/loopback/CGNAT/decimal/hex/octal/IPv6-mapped IPv4 addresses at every hop (`web.search` and `web.fetch` enforce `net.hosts` consistently).
- **`desktop-tool` & `exec-tool`:** Requires `needs_approval()` (`_approved`) on mutating desktop actions (`open_app`, `open_url`, `type`, `keys`, `click`, `click_text`, non-read `system.power`) and `shell.run`/`shell.script`/`system.kill`; bans shell interpreters (`cmd`, `powershell`, `pwsh`) cleanly when `apps` allowlist is unset; eliminates rogue `%USERPROFILE%\Pictures\Screenshots` writes; marks `side_effect: true`.
- **`telegram-pc` & `tools-native`:** Enforces `owner` verification inside `telegram.handle`, removes `__`->`.` tool routing bypass, validates `photo_path` via `grant.readable`, deduplicates `notify_approval`; caps XLSX zip entry/total inflate (`64`/`128 MiB`).
- **Edition Gateway & Packaging:** [`gateway.mjs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/gateway.mjs) checks pre-auth IP rate limits (`withinBudget`) before token hashing, ignores spoofed `X-Forwarded-For` from non-trusted peers, and applies strict auth-failure lockouts; [`build-edition.ps1`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/tools/edition/build-edition.ps1) `-Zip` excludes `data/` (`gateway-token`, logs, runtime state).
