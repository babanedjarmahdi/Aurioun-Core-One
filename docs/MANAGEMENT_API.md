# Management and capability API

`aurioun serve [--port N]` serves the web console at `/` and HTTP/1.1 + JSON on **127.0.0.1 only**. On start it prints one line:
`{"listening": "http://127.0.0.1:PORT", "pid": N}`. Errors are
`{"error": {"code", "message"}}` with a matching HTTP status. The CLI calls the same
engine functions, so anything the CLI can do the API can do, and a GUI needs nothing
else.

## Authentication

Optional and off by default. Set `api_token` in `config/aurioun.json`, or export `AURIOUN_API_TOKEN` before
`serve` (the environment variable wins; a blank value means no token):

- With a token set, every route under `/v1/*` and `/files/*` requires `Authorization: Bearer <token>` and
  answers `401 Unauthorized` (with `WWW-Authenticate: Bearer`) otherwise. The token is compared in constant
  time over SHA-256 digests, after the usual Host/Origin check.
- Still public, so a browser can load the console: `GET /`, `/index.html`, `/favicon.ico` and `GET /v1/health`.
- The web console asks for the token and keeps it in the page; `GET /v1/config` returns `"api_token": "***"`
  and never the value itself.
- The Core removes `AURIOUN_API_TOKEN` from the environment of every component it starts, and a manifest
  cannot put it back, so Experts never inherit the token.
- With no token configured the API is open on loopback exactly as before.
- Prefer `AURIOUN_API_TOKEN` over the file: components run as the same OS user with advisory
  (not OS-enforced) filesystem permissions, so one that wants the token can read
  `config/aurioun.json`; only inheritance through the environment is blocked. A token shorter
  than 16 characters is refused at startup, since the API does not throttle failed attempts.
- Requests are authenticated from the request head, before the body is read.

| Method | Path | Body | Purpose |
| --- | --- | --- | --- |
| GET | `/v1/health` | | liveness |
| GET | `/v1/status` | | memory of Core and every Expert tree, failures, circuits, evictions, hardware |
| GET | `/v1/config` | | effective configuration |
| GET | `/v1/hardware` | | CPU features (CPUID), RAM |
| GET | `/v1/capabilities` | | everything the Core can do right now |
| GET | `/v1/components` | | installed components, versions, usability, problems |
| GET | `/v1/components/{id}` | | one component incl. manifest |
| POST | `/v1/components/install` | `{"path", "activate"?}` | install a version from a directory |
| POST | `/v1/components/{id}/activate` | `{"version"}` | switch version |
| POST | `/v1/components/{id}/rollback` | | previous version |
| POST | `/v1/components/{id}/enable` / `disable` | | |
| POST | `/v1/components/{id}/load` / `unload` | | start + load model / stop process |
| DELETE | `/v1/components/{id}/versions/{v}` | | remove an inactive version |
| POST | `/v1/diagnose` | | start, load and health-check every component |
| POST | `/v1/refresh` | | re-read `experts/` from disk |
| POST | `/v1/ask` | `{"request", "data"?, "file_name"?, "files"?, "conversation"?}` | understand, plan, run, verify |
| POST | `/v1/invoke` | `{"capability", "input", "component"?}` | call one capability directly |
| POST | `/v1/memory` | `{"text"}` | remember |
| GET | `/v1/memory?q=...&k=5` | | recall |
| POST | `/v1/shutdown` | | stop the server and every Expert |
| GET | `/v1/models` | | OpenAI-compatible model list (`aurioun-core-one`) |
| POST | `/v1/chat/completions` | OpenAI chat request | last user message → `ask`, reply as text (JSON or SSE stream); title-generation requests return a title and run nothing |

Setting `AURIOUN_DEBUG_CHAT=<file>` before `serve` writes the last chat request body to
that file. It may contain the user's text, so use it for troubleshooting only.

Attachments: `/v1/ask` accepts one legacy text file (`data` + `file_name`) or several
files as `files: [{"name": s, "text": s} | {"name": s, "base64": s}]` (at most 32 files,
32 MiB request body, 24 MiB per file). Every file is written under
`data/files/uploads/<stamp>/<name>`; a capability input template can use
`$ATTACHMENTS` (array of `{path, name}`), `$ATTACHMENT_PATHS`, `$ATTACHMENT_NAMES`,
or the first file as `$ATTACHMENT` / `$ATTACHMENT_NAME`. The request alone decides the
route; the files never do.

Example `/v1/ask` response (trimmed):

```json
{
  "status": "conflict",
  "answer": {"property_type": "شقة", "area_m2": 80, "status": null},
  "reconciliation": {"conflicts": ["status"], "fields": {"status": {"status": "conflict",
     "values": {"listing-classifier": "للإيجار", "listing-rules": "متوفر"}}}},
  "plan": [{"step": "listing-classifier:listing.classify", "parallel": true}, ...],
  "steps": [{"component": "listing-classifier", "version": "2.0.0", "ok": true, "latency_ms": 0.4, ...}],
  "understanding": {"language": "fr", "intent": {"type": "delegate", "routes": [...]}},
  "timing_ms": {"understand": 0.09, "total": 1.9}
}
```

Caller checks (no authentication, so these stop other websites): Host must be 127.0.0.1 / localhost / [::1] on this port; a browser Origin must be this server; POST must be `Content-Type: application/json`. Violations get 403.
