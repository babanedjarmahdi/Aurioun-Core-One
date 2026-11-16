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

Request: `{"id": <int>, "op": "<name>", ...}`.

Response: `{"id": <int>, "ok": true, "result": {...}}` or
`{"id": <int>, "ok": false, "error": {"code": "<CODE>", "message": "...", "retryable": <bool>}}`.

| op | Request fields | Result |
| --- | --- | --- |
| `hello` | `protocol` (int) | `component`, `version`, `protocol`, `capabilities` (names) |
| `health` | - | `status` (`ready`, `idle`, `degraded`), `loaded` (bool), `rss_mb` (number or null) |
| `load` | - | `loaded: true`, `load_ms` |
| `unload` | - | `loaded: false` |
| `invoke` | `capability`, `input`, optional `deadline_ms` | capability-specific object matching the manifest's `output_schema` |
| `shutdown` | - | `{}` then the process exits with code 0 |

Rules:

- `hello` must not load models. A component starts cheap and loads on the first `invoke`
  or an explicit `load` (lazy loading is a protocol guarantee, not a convention).
- `invoke` on an unloaded component loads it first.
- `unload` releases model memory but keeps the process alive.
- A component that cannot answer must return an error. It must never substitute a default
  prediction.

## Error codes

| Code | Meaning | Retryable |
| --- | --- | --- |
| `BAD_REQUEST` | malformed JSON, unknown op, missing field | no |
| `UNKNOWN_CAPABILITY` | capability not offered by this component | no |
| `INVALID_INPUT` | input does not match `input_schema` | no |
| `NOT_READY` | dependency or model missing | no |
| `INTERNAL` | unexpected failure inside the component | yes |

The Core adds its own outcomes around these: `TIMEOUT` (deadline passed, process killed
and restarted), `CRASHED` (process exited mid-request) and `UNAVAILABLE` (circuit open
after repeated crashes).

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
