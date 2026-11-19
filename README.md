# Aurioun Core One

A small, CPU-first intelligence core. It understands a request, plans it, sends the
specialised work to independently installable **Experts**, checks what comes back, and
says plainly whether the Experts agree, conflict, are uncertain, or whether it cannot
answer at all.

- Native Rust Core: one 1.1 MB executable, 6 MB resident when idle, 0% CPU when idle,
  answering 31 ms after start.
- Experts are separate processes in any language, behind one small protocol
  (`spec/PROTOCOL.md`). A crashing, hanging or leaking Expert is contained and restarted.
- GPU, Ollama and Hermes are all optional; none is needed to run.
- An optional local language model (Mixture-of-Experts by default) answers what nothing
  else understands, marked unverified. The Core picks the model that fits each machine
  (`aurioun models`), or uses the one pinned in `config/aurioun.json`.

Read **`STATUS.md`** for what is verified, what is not, and the known limitations.

## Layout

```
core/                    the Core (Rust): library + `aurioun` CLI/server
experts/<id>/<version>/  installed Experts: component.json + code + model
  listing-classifier/2.1.0   native Rust classifier (active); 2.0.0 / 1.0.0 kept for rollback
  listing-rules/2.0.0        rule-based extractor, native Rust (active); 1.x JavaScript kept
  text-encoder/1.1.0         multilingual encoder + intent head, native Rust (active)
  llm-local/1.0.0            optional local language model runner (llama.cpp); the model
                             itself is chosen per machine, see docs/LANGUAGE_MODELS.md
experts-src/             source of native Experts (Rust workspace members)
spec/                    component manifest schema + protocol
training/                exporters from training environments to Expert formats
tools/                   conformance checker, CPU probe, profilers, system benchmark
benchmarks/              laptop procedure + measured results
config/                  example configuration
docs/                    architecture, guides, reports
```

## Build and test (development machine)

Needs Rust (rustup). Node 18+ is optional (tests of the JavaScript rule versions kept for rollback).

```bash
powershell -ExecutionPolicy Bypass -File build.ps1
```

Then make a zip for another machine (no Rust needed there):

```bash
powershell -ExecutionPolicy Bypass -File build.ps1 -Package
```

## Use

```bash
target/release/aurioun.exe ask "Appartement F3 à louer centre ville 80m2 acte notarié"
```

```bash
target/release/aurioun.exe ask "calculate (1250 * 3) / 4"
```

```bash
target/release/aurioun.exe components
```

```bash
target/release/aurioun.exe serve
```

`serve` runs the **web console** (open `http://127.0.0.1:7311/` in a browser; see
`docs/WEB_CONSOLE.md`) and the management and capability API on the same port (see
`docs/MANAGEMENT_API.md`). `aurioun mcp` runs the same capabilities as an MCP server
for agent hosts such as Hermes Agent (see `docs/INTEGRATIONS.md`).

## Benchmarks

Benchmark this machine:

```bash
python tools/bench/system_bench.py --label this-machine
```

On a target laptop, from the unpacked zip:

```bash
powershell -ExecutionPolicy Bypass -File benchmarks/run-on-this-machine.ps1 -Label machine-a
```

Results and their interpretation: `docs/BENCHMARKS.md`, `docs/COMPATIBILITY.md`.

## Documentation

| Topic | File |
| --- | --- |
| Architecture and decisions | `docs/ARCHITECTURE.md` |
| Component interface | `spec/PROTOCOL.md`, `spec/component.schema.json` |
| Writing and installing an Expert | `docs/EXPERT_GUIDE.md` |
| Training and model deployment | `docs/TRAINING_AND_DEPLOYMENT.md` |
| Configuration | `docs/CONFIGURATION.md` |
| Management API | `docs/MANAGEMENT_API.md` |
| Web console | `docs/WEB_CONSOLE.md` |
| Dependencies | `docs/DEPENDENCIES.md` |
| Benchmark report | `docs/BENCHMARKS.md` |
| CPU compatibility (target laptops) | `docs/COMPATIBILITY.md` |
| Local language models (MoE, auto choice per machine) | `docs/LANGUAGE_MODELS.md` |
| Ollama and Hermes | `docs/INTEGRATIONS.md` |
| Audit of the original project | `docs/AUDIT.md` |
