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

## OpenCode: implemented and verified

Two independent connections, both in `~/.config/opencode/opencode.jsonc` (backup of the
previous file: `opencode.jsonc.bak-2026-11-17`):

1. **Aurioun as a model** (`provider.aurioun`, `"model": "aurioun/aurioun-core-one"`).
   OpenCode talks to `http://127.0.0.1:7311/v1` (`GET /v1/models`,
   `POST /v1/chat/completions`, streaming supported).
   - **Needs `aurioun serve` running.** If it isn't, OpenCode reports `ECONNREFUSED`.
   - Replies are reports of a real `ask`: listing fields with each Expert's value,
     conflicts, calculations and memory. Anything else is answered with an explicit
     "cannot answer". It is not a general language model; it never emits tool calls.
   - OpenCode's title requests ("You are a title generator…") get a title taken from
     your words and are **not executed**, so nothing runs twice.
2. **Aurioun as tools** (`mcp.aurioun`, `type: local`, command `aurioun.exe --root … mcp`).
   OpenCode starts it on demand; any model (Groq, Ollama…) can call the 8 tools.

Verified with OpenCode 1.19.6 itself:

- `opencode models aurioun` lists `aurioun/aurioun-core-one`;
- `opencode mcp list` reports `aurioun connected`;
- `opencode run -m aurioun/aurioun-core-one "…"` handled a French listing (both Experts
  agree), a calculation (937.5), remember / recall (one note saved, not two), and an
  off-topic request (explicit refusal).

The OpenCode desktop app had also started the MCP server from the new config.

Why it stopped working before: OpenCode's model pointed at
`http://127.0.0.1:3000/v1`, the old TerraFlow API bridge, which was not running.

## Hermes: implemented; registration lost when Hermes was reinstalled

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

Later on 2026-11-17 Hermes' installer started a fresh install, which removed the Hermes
program folder and the `config.yaml` holding this registration. The install stopped after
its first stage. Once Hermes is installed again, run the `hermes mcp add` command above
again (answer `Y` to enable the tools), then `hermes mcp test aurioun`.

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

## Ollama: not used

The local language model runs in a bundled llama.cpp server instead (`experts/llm-local`,
see `docs/LANGUAGE_MODELS.md`), so clients need no Ollama install. The design below is
kept for reference.

### Original design (not implemented)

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
