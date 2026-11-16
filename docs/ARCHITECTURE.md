# Aurioun Core One - architecture

Status of this document: the contract layer and two Experts are implemented and measured.
The native Core described in section 3 is **designed but not built** (see `STATUS.md`).

## 1. Shape

```
                 management API (HTTP/JSON, localhost)      future GUI talks only to this
                              |
   +--------------------------+---------------------------+
   |                    Aurioun Core (native)             |
   |  understand -> plan -> route -> verify               |
   |  registry | supervisor | scheduler | memory | logic  |
   +----+-----------------+----------------+--------------+
        | ACP v1 (JSON lines over stdio, one process per component)
   +----+-----+     +-----+------+    +----+---------+
   | Expert   |     | Expert     |    | Adapter      |
   | (Python) |     | (Node)     |    | Ollama / MCP |
   +----------+     +------------+    +--------------+
```

The Core decides *what* has to happen. Experts do the work that needs a model or a
specialised algorithm. Nothing in the Core imports an Expert; it only reads manifests and
exchanges messages.

## 2. Decisions and why

| Decision | Reason | Cost accepted |
| --- | --- | --- |
| Components are separate processes speaking JSON lines on stdio | The only boundary that contains a crash, a leak or a hung native library; works for any language with no FFI; trivially testable from a shell | ~0.2-2 ms of pipe and JSON overhead per call (measured, see benchmarks); one process per loaded Expert |
| A manifest (`component.json`) declares everything the Core needs | Install, compatibility and resource decisions can be made without starting the component, and a GUI can show them | Manifest numbers can go stale; `memory.measured` marks whether they came from a benchmark |
| Versions live side by side on disk, an `ACTIVE` file selects one | Install, update and rollback become atomic file operations | Disk use grows until old versions are removed |
| Lazy loading is a protocol rule (`hello` must not load models) | Idle cost of an installed-but-unused Expert is one small process or nothing | First call pays the load time |
| No shared weights between components | The two existing Experts share no architecture; sharing across processes would need a memory-mapped weight format neither runtime uses | Revisit only when two Experts use the same encoder |
| JSON, not Arrow/FlatBuffers, on the wire | Payloads are short texts and small label objects; serialisation is not the bottleneck (inference and feature extraction are) | Unsuitable for images/audio: those should pass file paths or shared-memory handles, to be added as protocol v2 when a vision or audio Expert exists |
| GPU is never required | Both Experts run on `CPUExecutionProvider`; target machines are CPU-only | None |

## 3. The Core (designed, not built)

Planned as one small native binary. Rust is the intended language: no runtime, a few MB of
resident memory, and safe concurrency for the supervisor. Modules:

- **registry** - scans `experts/`, validates manifests against `spec/component.schema.json`,
  checks runtime, CPU features (runtime detection, no AVX2 assumption) and Core-version
  compatibility; install / remove / enable / disable / activate / rollback.
- **supervisor** - owns child processes: start, `hello` handshake within
  `startup_timeout_ms`, per-call deadline, kill on timeout, restart with back-off up to
  `max_restarts`, then circuit-open (`UNAVAILABLE`).
- **scheduler** - bounded concurrency sized to physical cores; admits a load only if
  `sum(loaded_mb)` stays under the configured budget, otherwise unloads the least recently
  used Expert first; `idle_unload_s` timers.
- **understanding** - normalisation, language detection, intent to capability matching.
  Deterministic first; an optional small language model (through the Ollama adapter) only
  for requests the rules cannot classify. A rules engine is not presented as intelligence:
  when nothing matches, the Core abstains.
- **logic** - arithmetic, comparisons, unit handling, validation of Expert outputs against
  their `output_schema`.
- **planner / orchestrator** - turns a request into a small DAG of capability calls, runs
  independent steps concurrently, reconciles overlapping answers (e.g. property type from
  both Experts), reports disagreement instead of hiding it.
- **memory / knowledge** - trait with a file-backed default (append-only log plus inverted
  index); replaceable through the same manifest mechanism (`kind: memory-provider`).
- **management API** - every administrative operation as a localhost HTTP/JSON endpoint;
  the CLI is a client of the same API.

## 4. What the measurements already say

On the development machine (i5-12400F), through the full process boundary:

- The rule Expert answers one listing in about 0.25 ms; the classifier in about 1.7 ms
  (INT8). The process boundary is therefore affordable.
- The Python classifier costs about 140 MB resident and 2.2 s to load, almost all of it
  importing scikit-learn/SciPy for the TF-IDF step, not the 4 MB model. **This is the first
  thing worth rewriting natively**: a native featuriser plus ONNX Runtime (or a hand-written
  forward pass for this small network) should bring it to a few MB and tens of ms.
- INT8 is about 1.6x faster than FP32 at batch 1; more threads do not help a model this
  small, so the default is one thread per Expert.

Full numbers: `benchmarks/results/this-machine/`.
