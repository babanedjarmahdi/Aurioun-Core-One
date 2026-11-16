# Ollama and Hermes (Phase 8 evaluation)

Nothing here is wired into the Core yet, because the Core is not built. This records what
was checked on the development machine and the integration design that follows from it.

## What is installed and what was verified

| Item | Finding | How it was checked |
| --- | --- | --- |
| Ollama | Client and server 0.33.3; server answers on `127.0.0.1:11434` | `GET /api/version` |
| Ollama models | **None installed** | `GET /api/tags` returned `{"models":[]}` |
| Hermes | Hermes Agent v0.21.0 (Nous Research), git install | `hermes --version` |
| Hermes tool interface | MCP client (`hermes mcp add/list/test`) and MCP server (`hermes mcp serve`) | `hermes mcp --help` |

Not verified: any model generation through Ollama (no model is installed, and pulling one is
a multi-GB download that was not attempted); any Hermes conversation; Hermes resource use.

## Roles

They are not alternatives.

- **Ollama** is a local model runtime: it serves language models over HTTP. For Aurioun it
  is one possible *language-model component* (`kind: language-model`), used only when the
  deterministic understanding layer cannot classify a request.
- **Hermes Agent** is an agent: it holds the conversation, decides which tools to call and
  calls them through MCP. It needs a model provider of its own (which can be Ollama).

## Design

1. `adapters/ollama` - an ACP component exposing `text.generate` / `text.embed` by calling
   Ollama's HTTP API. If Ollama is absent, the component reports `NOT_READY` and the Core
   keeps working without it.
2. `adapters/hermes` - a small MCP server (stdio) that lists every *enabled* Aurioun
   capability as an MCP tool, generated from the manifests' `input_schema`, and forwards
   calls to the Core's management API. Registered once with `hermes mcp add`.

Direction of dependency: Hermes -> Aurioun (as tools) and Aurioun -> Ollama (as an optional
model). The Core depends on neither.

## CPU-only caveat for the target laptops

A language model is by far the heaviest thing in this picture. On a 2nd-generation i3 with
no AVX2, only very small quantised models (around 1 GB or less) are realistic, at a few
tokens per second, and Hermes-style tool calling needs a model that follows tool schemas
reliably. This must be measured on the laptops before anything is promised; until then the
Core's default path must not require a language model at all.
