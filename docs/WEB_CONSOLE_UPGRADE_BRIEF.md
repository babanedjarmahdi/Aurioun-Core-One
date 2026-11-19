# Brief: turn the Aurioun web console into a Dashboard, Control Panel and Benchmark platform

Audience: the coding model doing the work. Read this whole file first.

## 1. What exists

- Project root: `E:\New folder (3)\TRF Project\Aurioun Core One` (Rust workspace).
- The web console is ONE file: `core/web/index.html` (HTML + CSS + vanilla JS). It is
  compiled into the binary with `include_str!` in `core/src/api.rs` and served at
  `http://127.0.0.1:7311/`. Editing it requires a rebuild.
- It already has: Arabic/English UI (`const T = { ar: {...}, en: {...} }`, RTL for
  Arabic), light/dark theme, pages Requests / Experts / Memory / System status, and a
  `resultCard()` renderer. Keep these and extend them.
- Read first: `docs/TOOLS_AND_EXPERTS.md`, `docs/MANAGEMENT_API.md`, `docs/WEB_CONSOLE.md`,
  `eval/README.md`, `STATUS.md`.

## 2. Hard rules

1. Keep it ONE self-contained file: no CDN, no npm, no external fonts or scripts (it runs
   offline on old laptops: 2nd-gen i3, 4 GB RAM). Charts = hand-written inline SVG.
2. Vanilla JS only; must stay fast (no work when a tab is hidden; poll at most every 5 s).
3. Every visible string goes through `t('key')` with both `ar` and `en` entries.
4. The API only accepts same-origin requests with `Content-Type: application/json` on
   POST (see `check_caller` in `api.rs`). Use the existing `api(method, path, body)` helper.
5. Never show secrets: do not display `data/secrets/*`, tokens or connection strings
   (mask `permissions.db.connections` values).
6. Writing actions (approve, activate, remove, model use/pull, config) need a confirm dialog.
7. Do not change Expert/tool code. Core changes only where section 5 says so.

## 3. API available now (all under 127.0.0.1:7311)

| Method | Path | Use |
| --- | --- | --- |
| GET | /v1/health, /v1/status, /v1/hardware, /v1/config | core version, supervisor (running components, memory, evictions, calls/failures per component), CPU/RAM, effective config |
| GET | /v1/components, /v1/components/{id} | components, versions, usable, problems, manifest (kind: tool / expert / language-model, permissions, persistent) |
| POST | /v1/components/{id}/activate {version}, /rollback, /enable, /disable, /load, /unload | lifecycle |
| DELETE | /v1/components/{id}/versions/{v} | remove an inactive version |
| POST | /v1/components/install {path, activate} ; /v1/diagnose ; /v1/refresh | install, health-check all, rescan |
| GET | /v1/capabilities | every capability |
| POST | /v1/ask {text} ; /v1/invoke {capability, input, component?} | requests |
| GET/POST | /v1/memory (?q=) ; {text} | notes |
| GET | /v1/approvals ; POST /v1/approvals/{id}/approve , /reject | pending writing actions (plan + diff) |
| GET | /v1/events | last 100 events (fs.changed, url.changed, db.changed, approval.requested) |
| GET | /v1/language-models ; POST /use {model} , /pull {model} ; DELETE /{id} | local LLM catalog, fit per machine, active model, adapters |
| POST | /v1/shutdown | stop the server |

Audit log file: `data/audit.jsonl` (not exposed yet — see section 5).

## 4. What to build (pages)

1. **Dashboard** (new default page): cards for Core version/uptime, CPU %, RAM used/free,
   components running/total, calls and failures (from /v1/status), active LLM + adapter
   (/v1/language-models), pending approvals count (red badge), last 10 events. Sparklines
   (inline SVG) of CPU/RAM/call latency kept in memory for the session (last 60 samples).
2. **Control panel**:
   - Components table grouped by kind (Tools / Experts / Language model) with
     permissions and persistent badges, version switcher, enable/disable/load/unload,
     diagnose button, problems shown in red.
   - Approvals inbox: each pending action with its plan; show `plan.diff` as a colored
     unified diff; Approve / Reject buttons.
   - Events stream: table, filter by type/source, auto-refresh.
   - Language models: catalog table (fits / RAM / est. tokens/s / installed), "use" and
     "pull" buttons, active model and adapters.
   - Permissions view (read-only from /v1/config): fs_read/fs_write folders, net, db (masked),
     desktop, approvers, approval mode, event rules.
3. **Benchmark platform**:
   - Run suites from the browser against the live Core and show scores, per-language
     breakdowns, error tables, latency (p50/p95) and history charts.
   - Suites and their scoring are defined in `eval/run.py` — reproduce the same metrics
     in JS: intents (/v1/ask understanding.intent), routing, quantities and order lists
     (/v1/ask answer.orders), retrieval (/v1/invoke text.embed → cosine → Recall@1/5/10,
     MRR, nDCG@10), blind listings (`eval/sets/listings_blind.jsonl`: final answer type and
     price via /v1/ask). Note: intents asks may write memory notes; run benchmarks only
     with a confirm warning, or use the endpoints of section 5.
   - Compare two runs side by side (delta colored green/red).
   - Show stored results from `eval/results/*.json` (Python harness output) next to browser runs.
4. Keep Requests, Memory, System pages working.

## 5. Small Core additions (allowed, in `core/src/api.rs` + `engine.rs`)

- `GET /v1/eval/sets` → list of `eval/sets/*.jsonl` and `training/*_test*.jsonl` with
  their rows (read-only, files inside the project only).
- `GET /v1/eval/results` → list + content of `eval/results/*.json`;
  `POST /v1/eval/results {label, report}` → save a browser run as `eval/results/<label>.json`
  (label: `[a-z0-9._-]{1,64}` only).
- `GET /v1/audit?limit=200` → last lines of `data/audit.jsonl`.
- Add a unit test for each route (see the tests at the end of `api.rs`).

## 6. Build, run, verify

```bash
powershell -ExecutionPolicy Bypass -File build.ps1
```

(or `cargo build --release -p aurioun-core`, then copy nothing: the console is inside
`target/release/aurioun.exe`). Stop the running server first
(`POST /v1/shutdown`), then start `target/release/aurioun.exe serve --port 7311`.

Done when: `cargo test --release --workspace` passes; every page works in Arabic (RTL) and
English, light and dark; no request to any host other than 127.0.0.1; a benchmark run in
the browser gives the same numbers as `python eval/run.py --label x` (± latency); the
approvals page approves an `fs.write` plan created with
`aurioun invoke fs.write "{\"path\":\"t.txt\",\"text\":\"x\"}"`.

## 7. Known facts to display honestly

- Telegram Expert is installed but needs `data/secrets/telegram-pc.json` (token empty).
- SQLite is not available (no C compiler); databases = PostgreSQL via psql.
- `listing.read` (LLM listing reader) is not routed by design (measured: no gain, 20x slower).
- Baselines: see `eval/README.md` and `STATUS.md`.
