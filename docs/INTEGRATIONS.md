# Ollama and Hermes

Neither is required. The Core runs, and its tests pass, with both absent. The Core
process loads no code from either (see `isolation` in `system.json`).

## Roles

- **Hermes Agent** (Nous Research): an agent that holds a conversation and calls tools
  over MCP. It needs its own language-model provider.
- **Ollama**: a local model runtime serving language models over HTTP.

They are not interchangeable. Hermes is the higher-level agent, and Aurioun is a tool
provider for it. Ollama could serve models to Hermes, or to Aurioun as an optional
language-model component.

Dependency direction: Hermes → Aurioun (MCP) and, later, Aurioun → Ollama (optional).
Aurioun depends on neither.

## Hermes: implemented and connected

`aurioun mcp` is a Model Context Protocol server (newline-delimited JSON-RPC 2.0 over
stdio; protocol versions 2025-06-18, 2025-03-26, 2024-11-05). It is compiled into the
Core binary, so it adds no process, port or dependency.

Tools exposed (generated from the registry at `tools/list` time):

| Tool | What it does |
| --- | --- |
| `aurioun_ask` | free-text request through understanding, planning, Experts and verification |
| `core_calculate` | exact arithmetic and comparisons |
| `memory_remember`, `memory_recall` | persistent memory |
| `aurioun_components`, `aurioun_status` | read-only inspection |
| one tool per capability of every usable Expert | e.g. `listing_classify`, `listing_extract`; schema = manifest `input_schema` |

Install, activate and remove are **not** exposed to agents.

Registered on this machine with (writes `~/AppData/Local/hermes/config.yaml`):

```bash
hermes mcp add aurioun --command "E:/New folder (3)/TRF Project/Aurioun Core One/target/release/aurioun.exe" --connect-timeout 30 --args --root "E:/New folder (3)/TRF Project/Aurioun Core One" mcp
```

Verified with Hermes' own test, which started the server and listed its tools:

```
hermes mcp test aurioun
  ✓ Connected (1359ms)
  ✓ Tools discovered: 8
```

Not verified: a Hermes conversation that calls the tools. That needs Hermes' configured
model provider, which may be a paid or external service, so it was not run. To try it:

```bash
hermes chat
```

Ask it, for example, to classify "شقة F3 للكراء 80m2".

To undo the registration:

```bash
hermes mcp remove aurioun
```

## Ollama: designed, not implemented

Ollama 0.33.3 is installed and its API answers on 127.0.0.1:11434, but **no model is
installed** (`GET /api/tags` returns `{"models": []}`). With nothing to run, an adapter
could not be verified, so none was built.

Design, for when a model is installed:

- `experts/ollama-llm/<version>/` would be an ACP component (`kind: language-model`)
  offering `text.generate` and `text.embed`. It would call Ollama's HTTP API and report
  `NOT_READY` when Ollama or the model is missing.
- The understanding layer would call it only for requests nothing else matches. Today
  those are answered `abstained`.

On the target laptops a language model is by far the heaviest component. On a
Sandy Bridge i3 without AVX2, only small quantised models (≤ ~1 GB) are plausible, at a
few tokens per second. Measure before relying on it; the Core's default path must not
need it.
