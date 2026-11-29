# Aurioun Component Protocol (ACP) v1

How the Core talks to any out-of-process component (Expert, tool, knowledge or memory
provider), whatever language it is written in.

## Transport

- The Core starts the component as a child process using `entrypoint` from its manifest,
  with the component's version directory as working directory.
- **stdin / stdout**: one JSON object per line, UTF-8, no pretty-printing.
- **stderr**: free-form logs. Never parsed.
- One request is answered by exactly one response carrying the same `id`. Requests are
  processed in order; a component is single-flight unless its manifest says
  `"concurrency" > 1`.

Process isolation is the default because it is the only boundary that survives a crash,
a memory leak or a hung native library in third-party code. Components that are trusted
and latency-critical can later be linked in-process behind the same message shapes.

## Messages

Request (Core -> component): `{"id": <int>, "op": "<name>", ...}`.

Response (component -> Core): `{"id": <int>, "ok": true, "result": {...}}` or
`{"id": <int>, "ok": false, "error": {"code": "<CODE>", "message": "...", "retryable": <bool>}}`.

Reverse call while serving an `invoke` (component -> Core -> component):
- Call: `{"call": <id>, "capability": "<name>", "input": {...}}` (Core enforces `MAX_CALL_DEPTH = 3`, re-entrant cycle prevention, and declared permissions).
- Reply: `{"call": <id>, "ok": true, "result": {...}}` or `{"call": <id>, "ok": false, "error": {"code": "<CODE>", "message": "...", "retryable": <bool>}}`.

Asynchronous event (component -> Core event bus):
- Event: `{"event": {"type": "<name>", "data": {...}}}` (valid JSON object carrying an `"event"` key; Core tags `"source": "<component-id>"` via `serde_json` and dispatches matching event rules. `invoke.request` events run under the emitting component's caller identity and cannot call `core.*` privileges).

| op | Request fields | Result |
| --- | --- | --- |
| `hello` | `protocol` (int) | `component`, `version`, `protocol` (must equal `1`), `capabilities` (names) |
| `health` | - | `status` (`ready`, `idle`, `degraded`), `loaded` (bool), `rss_mb` (number or null) |
| `load` | - | `loaded: true`, `load_ms` |
| `unload` | - | `loaded: false` |
| `invoke` | `capability`, `input`, optional `deadline_ms` | capability-specific object matching the manifest's `output_schema` |
| `shutdown` | - | `{}` then the process exits with code 0 |

Rules:

- `hello` must return `"protocol": 1` and must not load models. A component starts cheap and loads on the first `invoke`
  or an explicit `load` (lazy loading is a protocol guarantee, not a convention).
- Every JSON request line must be a JSON object (`BAD_REQUEST` otherwise), and `invoke` must validate the capability name (`UNKNOWN_CAPABILITY`) *before* triggering model load.
- `invoke` on an unloaded component loads it first.
- `unload` releases model memory and cancels background watchers, keeping the process alive with `loaded: false`.
- A component that cannot answer must return an error or explicit `"abstain": true`. It must never substitute a default prediction.

## Error codes

| Code | Meaning | Retryable |
| --- | --- | --- |
| `BAD_REQUEST` | malformed JSON, unknown op, missing field | no |
| `UNKNOWN_CAPABILITY` | capability not offered by this component | no |
| `INVALID_INPUT` | input does not match `input_schema` | no |
| `NOT_READY` | dependency or model missing | no |
| `INTERNAL` | unexpected failure inside the component | yes |

The Core adds its own outcomes around these:

| Code | Meaning |
| --- | --- |
| `TIMEOUT` | deadline passed; the whole process tree is killed and restarted on the next call |
| `CRASHED` | the process exited mid-request, including being stopped by the memory ceiling |
| `UNAVAILABLE` | circuit open for 30 s after `max_restarts` consecutive failures |
| `RESOURCE_EXHAUSTED` | the component cannot fit in the memory budget, even after evicting idle components |
| `INCOMPATIBLE` | `hello` identity differs from the manifest, or the manifest cannot run on this machine |

## Entrypoint resolution

- `${name}` → the interpreter configured under `runtimes.name` (e.g. `${python}`).
- `${dir}` → the version directory.
- A command containing `/` or `\` → relative to the version directory (`.exe` optional
  on Windows).
- A bare command → searched on `PATH`.
- Working directory = the version directory.

## What the Core enforces around every component

- **Startup:** `hello` within `health.startup_timeout_ms`, with an identity that matches
  the manifest.
- **Deadlines:** each `invoke` within `health.invoke_timeout_ms`.
- **Process tree (Windows):** the component and everything it starts run in one Job
  Object. Stopping kills the whole tree; crash dialogs are suppressed.
- **Memory ceiling (Windows):** committed memory ≤ `hard_memory_factor` ×
  `memory.loaded_mb` (default 3×, at least 128 MB).
- **Memory budget:** the sum of `memory.loaded_mb` of running components ≤
  `memory_budget_mb`; least recently used idle components are stopped to make room.
- **Schemas:** input checked against `input_schema` before sending, output against
  `output_schema` before use.
- **Idle stop:** components unused for `health.idle_unload_s` are stopped.
- **Logs:** stderr goes to `data/logs/<id>.log`.

## Routing (optional, per capability)

```json
"routing": {"keywords": [...], "min_hits": 2,
            "input_template": {"texts": ["$TEXT"]}, "output_path": "/predictions/0"}
```

The Core's understanding layer sends free text to a capability when at least `min_hits`
keywords occur in the request (word boundaries, normalised text). `$TEXT` in the template
is replaced by the request; `output_path` (JSON pointer) selects the answer to reconcile
with other Experts.

## Lifecycle on disk

```
experts/<id>/<version>/component.json   manifest (see component.schema.json)
experts/<id>/<version>/...              code, vendored libraries, model files
experts/<id>/ACTIVE                     text file holding the active version
experts/<id>/DISABLED                   present when the component is disabled
```

Install = add a version directory and validate it. Activate = rewrite `ACTIVE`. Rollback =
rewrite `ACTIVE` to the previous version. Remove = delete a version that is not active.
All of these are file operations, so a management UI needs no access to component internals.
