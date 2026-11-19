# Writing, installing and replacing an Expert

An Expert is any program that speaks ACP v1 (`spec/PROTOCOL.md`) on stdin/stdout and
ships a `component.json` (`spec/component.schema.json`). The Core never links it,
imports it, or needs to know its language.

## 1. Minimum viable Expert

A directory `<id>/<version>/` with:

- `component.json`
- the program it names in `entrypoint`
- whatever files the program needs (model, vendored libraries)

The program reads one JSON object per line and answers each with one line carrying the
same `id`. It must implement `hello`, `health`, `load`, `unload`, `invoke` and
`shutdown`. It must not load models in `hello`, and it must return an error rather than a
default answer when it cannot do the job.

Working references:

| Expert | Language | File |
| --- | --- | --- |
| listing-classifier 2.0.0 | Rust | `experts-src/listing-classifier-native/src/main.rs` |
| listing-classifier 1.0.0 | Python | `experts/listing-classifier/1.0.0/server.py` |
| listing-rules 2.0.0 | Rust | `experts-src/listing-rules-native/src/main.rs` |
| text-encoder 1.1.0 | Rust | `experts-src/text-encoder-native/src/main.rs` |
| listing-rules 1.1.0 | Node | `experts/listing-rules/1.1.0/server.mjs` |
| test fixture (misbehaves on purpose) | Rust | `core/src/bin/acp-fixture.rs` |

## 2. Entrypoint

| `command` | Resolved as |
| --- | --- |
| `${python}`, `${node}` (any name in `config.runtimes`) | the configured interpreter |
| a path containing `/` or `\` | relative to the version directory; `.exe` may be omitted on Windows |
| `${dir}` | the version directory |
| a bare name | searched on `PATH` |

The working directory is always the version directory. Environment variables in
`entrypoint.env` are added (for example `OPENBLAS_NUM_THREADS=1`).

## 3. Making it reachable from free text (optional)

Add `routing` to a capability, with example requests (routing by meaning, see
`docs/ROUTING.md`), keywords, or both:

```json
"routing": {
  "examples": ["Vends villa R+2 400 m² avec jardin", "شقة F3 للكراء وسط المدينة", "Plot of land for sale 800 m2"],
  "keywords": ["villa", "appartement", "شقة", "à louer"],
  "min_hits": 2,
  "input_template": {"texts": ["$TEXT"]},
  "output_path": "/predictions/0"
}
```

With a text encoder installed, the Core routes a request to the capability whose
`examples` are closest in meaning; no retraining is needed when an Expert is added.
A capability with examples only is reachable by meaning only. Keywords are matched on word boundaries after normalisation (letters folded, lower case,
diacritics removed). `$TEXT` is replaced by the request. `output_path` is a JSON pointer
to the single answer the Core should reconcile. Without `routing`, the capability is
still callable directly (`/v1/invoke`, MCP, CLI `invoke`).

For reconciliation, use field names other Experts use for the same thing
(`property_type`, `status`, …). Either return plain values, or `{"label", "confidence"}`
objects, plus an optional `abstain` boolean.

## 4. Check it before installing

```bash
python tools/conformance/acp_check.py path/to/<id>/<version>
```

It runs 19 protocol checks and measures:

- start-up time
- memory when idle, loaded and after unload
- load time
- latency at batch sizes 1, 8 and 32

Copy the measured memory into `memory.idle_mb` / `memory.loaded_mb` and set
`"measured": true`. The Core uses `loaded_mb` for its budget and for the hard memory
ceiling (3× by default). The tool's sample inputs are listing texts, so Experts with
other input shapes need their own samples.

## 5. Install, switch, roll back

| Action | CLI | API |
| --- | --- | --- |
| install | `aurioun install <dir> [--activate]` | `POST /v1/components/install {"path", "activate"}` |
| make a version active | `aurioun activate <id> <version>` | `POST /v1/components/{id}/activate {"version"}` |
| undo the last activation | `aurioun rollback <id>` | `POST /v1/components/{id}/rollback` |
| delete an inactive version | `aurioun remove <id> <version>` | `DELETE /v1/components/{id}/versions/{v}` |
| disable / enable | `aurioun disable <id>` | `POST /v1/components/{id}/disable` |
| health check everything | `aurioun diagnose` | `POST /v1/diagnose` |

Installation copies into a staging directory and renames it into place. Activation
refuses incompatible versions, for example ones that need a CPU feature the machine
lacks, a missing runtime, or more memory than the budget. Switching versions stops the
old process; the next call starts the new one.
