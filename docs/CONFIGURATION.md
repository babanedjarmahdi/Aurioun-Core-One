# Configuration

The Core runs with no configuration file. To change anything, create
`config/aurioun.json` (example: `config/aurioun.example.json`) or pass
`--config <file>`. Unknown keys are rejected so typos do not pass silently.

| Key | Default | Meaning |
| --- | --- | --- |
| `experts_dir` | `experts` | Where components are installed (relative to the project root) |
| `data_dir` | `data` | Memory store and component logs (`data/logs/<id>.log` = stderr) |
| `runtimes` | python: `.venv-experts/Scripts/python.exe`, node: `node` | Substituted for `${name}` in entrypoints |
| `memory_budget_mb` | 1024 | Sum of running components' `memory.loaded_mb` may not exceed this; least recently used idle components are stopped to make room |
| `min_free_ram_mb` | 256 | Below this much free RAM, idle components are stopped (checked every sweep and before each start) |
| `max_concurrency` | 0 = logical CPUs / 2, clamped to 1..4 | Expert calls in flight at once |
| `api_port` | 7311 | Management API, bound to 127.0.0.1 |
| `sweep_interval_s` | 5 | Idle and memory-pressure checks |
| `min_confidence` | 0.6 | Expert answers below this are treated as uncertain |
| `hard_memory_factor` | 3.0 | Per-component committed-memory ceiling = factor × `loaded_mb` (at least 128 MB); 0 disables |
| `language_model.model` | `auto` | `auto` = the Core picks the best catalog model this machine can run; a catalog id pins one; `none` turns it off. Change it with `aurioun models use …` or by editing the file |
| `language_model.catalog` | `config/models.json` | Model catalog (ids, sizes, SHA-256, RAM, languages, adapters) |
| `language_model.models_dir` | `data/models` | Downloaded models, the llama.cpp runtime and `active.json` |
| `language_model.languages` | `["ar","fr","en"]` | `auto` only picks models supporting all of these |
| `language_model.prefer_moe` | true | Among fitting models, Mixture-of-Experts first |
| `language_model.max_ram_mb` | 0 = half of physical RAM | RAM the model may use |
| `language_model.min_tokens_per_s` | 3 | `auto` skips models estimated slower than this |
| `language_model.context` | 0 = catalog value | Context window in tokens (more context = more RAM) |
| `language_model.threads` | 0 = physical cores | Generation threads |
| `language_model.fallback` | true | Requests nothing else understands go to the model (answer marked unverified) instead of `abstained` |

See `docs/LANGUAGE_MODELS.md` for how the choice is made and how to add your own model.
| `permissions.fs_read` / `fs_write` | `["data/files"]` | Folders components may read / write (writes need approval and are backed up to `data/backups`) |
| `permissions.net` | `{"enabled": false, "hosts": []}` | Internet for web, telegram-pc; `hosts` is an allowlist for `api.call` and watchers (empty = nothing allowed for `api.call` and `url.watch`, previously any public host; `web.search` and `web.fetch` stay GET-only for any public host; local / private addresses only when listed) |
| `permissions.db` | off | `connections` (name → `postgres://…`), `allow_writes` |
| `permissions.desktop` | off | Mouse, keyboard, screen, windows, starting `apps` (empty = any found) |
| `permissions.exec` | off | Reserved for running programs |
| `permissions.approvers` | `[]` | Components that may approve pending actions on your behalf (e.g. `telegram-pc` relaying your button press) |
| `permissions.approval` | `required` | `none` runs writing actions at once (still backed up and audited) |
| `events.rules` | `[]` | `{"on": {"type", "source", "match"}, "do": {"capability", "input"}}`; `$data.<key>`, `$event`, `$type`, `$source` in the input |
| `runtimes.psql` | — | Path to `psql.exe` for the db tool |

Approvals: `aurioun approvals`, `aurioun approve <id>`, `aurioun reject <id>` (or the API,
or Telegram buttons). Every side effect is logged in `data/audit.jsonl`; events in
`data/events.jsonl`. See `docs/TOOLS_AND_EXPERTS.md`.

Per-component settings live in each `component.json`:

- `health.startup_timeout_ms`, `health.invoke_timeout_ms`;
- `health.idle_unload_s`: stop the process after this long unused, 0 = never;
- `errors.max_restarts`: consecutive failures before the circuit opens for 30 s;
- `errors.on_crash`: `restart` or `disable`;
- `entrypoint.env`: for example `AURIOUN_KERNELS=baseline|avx` to force a kernel level in
  the native Experts, `AURIOUN_THREADS=n` for the text encoder's worker threads (default:
  logical CPUs, at most 4; results do not depend on it), or `AURIOUN_PRECISION=fp32` for
  the Python classifier.

Project root discovery, in order:

1. `--root`
2. the `AURIOUN_ROOT` environment variable
3. the nearest parent of the current directory containing `spec/PROTOCOL.md`
4. the same search from the executable's directory

## Suggested settings for the target laptops

These are untested until the laptop benchmarks run.

| | Machine A (i5 6th gen, likely 8 GB) | Machine B (i3 2nd gen, likely 4 GB) |
| --- | --- | --- |
| `memory_budget_mb` | 512 | 160 (native classifier + rules = 78 MB declared) |
| `min_free_ram_mb` | 512 | 384 |
| `max_concurrency` | 0 (= 2) | 1 |
| listing-classifier version | 2.0.0 | 2.0.0 (1.0.0 needs 140 MB and 3 s per cold start) |
