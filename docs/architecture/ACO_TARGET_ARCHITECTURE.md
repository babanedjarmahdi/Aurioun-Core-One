# ACO Target Architecture (Aligned Implementation Reference)

**Canonical Authority:** [`ACO_ARCHITECTURAL_CONSTITUTION.md`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun%20Core%20One/docs/architecture/ACO_ARCHITECTURAL_CONSTITUTION.md)

---

## 1. Core vs Component Topology

Aurioun Core One (`core/`) acts strictly as **orchestrator ("Maestro")**; domain reasoning, external tools, and local model inference live in **15 independent ACP v1 process components** under `experts/`.

```mermaid
flowchart TB
    CLI["CLI (`core/src/main.rs`)"] --> ENG
    API["HTTP API (`core/src/api.rs`) + Web UI"] --> ENG
    OAI["OpenAI Adapter (`core/src/openai.rs`)"] --> ENG
    MCP["MCP Server (`core/src/mcp.rs`)"] --> ENG

    subgraph Core["aurioun-core (`core/src/`)"]
        ENG["Engine (`engine.rs`)"]
        UND["Understand & Text (`understand.rs`, `text.rs`)"]
        PLN["Planner DAG (`planner.rs`)"]
        ORCH["Orchestrator & Logic (`orchestrator.rs`, `logic.rs`)"]
        SUP["Supervisor & OS Isolation (`supervisor.rs`, `osproc.rs`)"]
        MEM["Hybrid Scoped Memory (`memory.rs`)"]
        PERM["Permissions, Approvals & Audit (`permissions.rs`)"]
        REG["Registry & Schema (`registry.rs`, `manifest.rs`, `schema.rs`)"]
        ENG --> UND
        ENG --> PLN
        ENG --> ORCH
        ENG --> SUP
        ENG --> MEM
        ENG --> PERM
        ENG --> REG
    end

    SUP <-->|"ACP v1 stdio JSONL + CallHook + EventBus"| EXP["Domain Experts (`real-estate`, `listing-rules`, `listing-classifier`, `text-encoder`, `commerce`, `llm-local`)"]
    SUP <-->|"ACP v1 stdio JSONL + Scoped Grants"| TOOLS["System & Helper Tools (`fs`, `web`, `db`, `exec`, `desktop`, `tools`, `units`, `reason`, `telegram-pc`)"]
```

---

## 2. Core Boundaries Enforced in Code

- **Zero Domain Knowledge in Core Production Modules:** Real-estate regexes, unit extraction, compound non-starter lists, `looking_for`/`non_specifie` sentinels, `derived` formulas, and domain prompts are declared by manifests (`manifest.rs`) rather than hardcoded in `understand.rs`, `planner.rs`, `text.rs`, `engine.rs`, or `openai.rs`.
- **Single-Process Modular IPC:** Zero in-process Python, C/SQLite, or GPU dependencies inside Core (`Cargo.toml` dependencies are strictly `serde`, `serde_json`, `regex`).
- **Capability-Driven Dispatch (`runtime.rs`):** Providers for a capability are sorted deterministically by `(circuit_open, fallback, id)`, skipping unhealthy/unusable versions cleanly.
- **Edition Awareness (`config.rs`):** `Config::edition` (`"universal"` default) scopes `Engine` component roots, status identity, and memory storage cleanly.
