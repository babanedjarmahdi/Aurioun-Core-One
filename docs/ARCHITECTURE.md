# Architecture

## 1. Shape

```
   GUI (future) ──HTTP/JSON──┐        agent host (Hermes) ──MCP/stdio──┐
                             v                                         v
   +---------------------------------------------------------------------------+
   |                         aurioun (one native process)                      |
   |  api.rs / mcp.rs / main.rs   thin front ends over engine.rs               |
   |  engine.rs        ask: understand -> plan -> run in parallel -> verify    |
   |  understand.rs    rules, keyword routing, then text.intent; else abstain  |
   |  logic.rs         exact arithmetic and comparisons                        |
   |  orchestrator.rs  flatten answers, agreement / conflict / uncertainty     |
   |  memory.rs        MemoryProvider trait; JSONL, BM25 + embedding vectors   |
   |  registry.rs      on-disk components, versions, activation, rollback      |
   |  manifest.rs      parse, validate, compatibility (CPU features via CPUID) |
   |  supervisor.rs    processes, deadlines, restarts, circuit, budget, LRU    |
   |  osproc.rs        Windows Job Objects: tree kill, memory ceiling          |
   +-------------+------------------------+-------------------------+---------+
                 | ACP v1: JSON lines over stdin/stdout, one process per component
     +--------+-------+   +--------+-------+   +--------+-------+   +--------+-------+
     | listing-       |   | listing-       |   | text-encoder   |   | any future     |
     | classifier 2.1 |   | rules 2.0      |   | 1.1 (MiniLM,   |   | Expert, any    |
     | Rust, 30 MB    |   | Rust, 13 MB    |   | ar/fr/en) Rust |   | language       |
     +----------------+   +----------------+   | 140 MB         |   +----------------+
                                               +----------------+
```

The Core decides what has to happen; Experts do the work that needs a model or a
specialised algorithm. The Core never imports an Expert. It reads manifests and
exchanges messages.

## 2. A request, step by step

1. **Understand** (`understand.rs`). Normalise the text and identify the language
   (ar / fr / en / mixed). Then check, in order:
   - the Core's own intents by exact rules: capabilities, remember, recall, calculate
     (operator words such as "fois", "ضرب", "% of" become symbols between numbers), and
     property search ("je cherche", "راني نحوس على", "looking for");
   - each usable capability's `routing.keywords` from its manifest (word-boundary matches
     on normalised text, at least `min_hits`);
   - a keyword-routed statement with clear listing evidence (3+ distinct routing keywords,
     or a number with an area / price unit) is final: the intent model only made such
     listings worse (measured on 2,550 texts) and costs ~20 ms;
   - otherwise, if the rules did not decide (keyword routing or nothing), the `text.intent` Expert
     when one is installed. Its answer replaces the keyword decision only at confidence
     >= 0.5 (an `out_of_scope` answer overrides a keyword match only at >= 0.8). A
     recognised listing with no keyword match goes to every capability that declares
     routing. A request phrased as a question (ending in ? or ؟) is never a listing or a
     note to save: those two intents are set aside and the next one is used, its
     probability renormalised over what is left;
   - routing by meaning (`router.rs`, `docs/ROUTING.md`): the same encoder pass gives the
     request's vector, scored against every capability's declared `routing.examples`.
     The closest capability (>= 0.55) takes requests that keywords decided or nobody
     understood; it overrides a decision of the intent model only if it is a capability
     the model cannot know (declared by examples alone). If every capability reached by
     meaning declines, the Core answers as decided before;
   - otherwise `Unknown`, answered with `abstained`.

   The result records `source` (`rules`, `model`, `keywords`, `meaning`, `none`), the
   model's prediction and the closest capabilities by meaning, so a wrong decision can be
   traced to the layer that made it.

   Memory uses the same encoder through `text.embed`: a note is stored with its vector,
   and recall ranks by 0.7 x cosine + 0.3 x keyword share (BM25 divided by the score of a
   note containing every query term). With vectors, the best note by meaning is returned
   when its cosine is >= 0.30, together with notes within 0.08 of it, plus any note
   matching at least half the query literally. Without an encoder, keywords only.
2. **Plan** (`planner.rs`, `engine.rs`).
   - A request that asks for several things is first split into clauses, only where a
     request verb follows a new line, a semicolon, a sequencing word (then / puis / ثم /
     بعدها) or and / et / و ("and remember", "واحسب"). Listings are written on several
     lines and may contain "ثم", so neither alone splits. Listing text such as
     "و سجل عقاري" (land register) is not cut.
   - Each clause is understood on its own (in parallel). A clause that refers to the
     most recent listing or search becomes a dependent step: "save it" / "سجلها" (saves
     the listing with the fields the Experts found), "price per m²" / "سعر المتر"
     (price ÷ area), or an expression naming fields ("price * 1.1"). Without an earlier
     listing such a step abstains and says why.
   - Steps run level by level; steps of one level run in parallel. A step whose source
     failed is `skipped`. The overall status is `ok` when every step is, `partial` when
     some are.
   - Within a single listing step, every matching capability is an independent sub-step
     run in parallel, as before. The plan and every step's result are returned.
3. **Execute** (`supervisor.rs`).
   - Each step's input is built from the manifest's `input_template` and validated
     against `input_schema`.
   - The supervisor starts the Expert if needed (admission against the memory budget,
     LRU eviction), then sends `invoke` with a deadline.
4. **Verify** (`schema.rs`, `orchestrator.rs`).
   - Outputs must match `output_schema` and contain `output_path`.
   - Answers are flattened to comparable fields.
   - Fields reported by more than one Expert are compared. Disagreement becomes
     `conflict`, and the merged value is `null` with each Expert's value shown.
   - Self-reported abstention or low confidence becomes `uncertain`, unless another
     Expert independently agrees.
   - A failed Expert among successful ones makes the status `partial`.

Statuses: `ok`, `partial`, `conflict`, `uncertain`, `abstained`, `error`.

## 3. Decisions and why

| Decision | Reason | Cost accepted / evidence |
| --- | --- | --- |
| Core in Rust, no async runtime, two dependencies (`serde`, `serde_json`) | Small binary (1.1 MB), 6 MB idle, no GC pauses, fast start (31 ms) | Threads instead of async; fine at this concurrency |
| Components are processes speaking JSON lines on stdio | Contains crashes, hangs and leaks; any language, no FFI | 1-2 ms per call through the boundary (measured) |
| Windows Job Object per component | Kills whole trees (venv `python.exe` is a launcher with a child), enforces a memory ceiling, suppresses crash dialogs | Windows-specific code; other OSes fall back to killing the direct child |
| Manifest holds routing vocabulary | Keeps the Core free of domain words; adding a domain means adding an Expert, not editing the Core | Keyword routing is coarse; that is stated, and the Core abstains when nothing matches |
| Versions side by side, `ACTIVE` file, `HISTORY` for rollback | Install, update and rollback are atomic file operations a GUI can drive through the API | Disk grows until old versions are removed |
| Admission is serialised and counted before release | Two simultaneous cold starts otherwise both saw free budget; found by benchmark, fixed, tested | Cold starts queue behind each other (rare) |
| Native rewrite of the classifier rather than ONNX Runtime from Rust | 98% of the Python Expert's load time and ~90% of its memory was the scientific Python stack used for TF-IDF; the network is ~4 M parameters | Featuriser had to match scikit-learn exactly: verified on 433 texts |
| Runtime CPU dispatch (SSE2 / AVX / AVX2+FMA), baseline x86-64 build | One binary for a 2nd-gen i3 (AVX, no AVX2) and modern CPUs | Kernels hand-written with intrinsics; tested for parity at each level |
| JSON on the wire, not Arrow or FlatBuffers | Payloads are short texts; serialisation is not the bottleneck | Binary payloads (images, audio) need protocol v2 |
| No weight sharing between Experts | Current Experts share no architecture | Revisit when two Experts use the same encoder |
| MCP server exposes capabilities, not administration | An agent should use capabilities; installing and removing components stays with a human operator | — |

## 4. What the measurements changed

| Finding | Action | Result |
| --- | --- | --- |
| Python classifier: 2.7 s load, 151 MB, 827 MB committed; sklearn/scipy/numpy imports dominate | Profiled step by step (`tools/profile`) | Rewrote it natively: 12 ms load, 22 MB |
| Committed memory mostly BLAS thread buffers | `OPENBLAS_NUM_THREADS=1` in the 1.0.0 manifest | 827 MB → 119 MB committed |
| Native network latency-bound at 8 accumulators | Explicit 4×8-lane SIMD dot products | Kernels now ~25 GFLOP/s on this CPU |
| GELU (f64 `erf` via `exp`) cost 86 µs per text, more than all matrix work | f32 rational `erf` (Eigen/XLA form), checked against f64 | 1.3 µs; parity unchanged |
| Matrices exceed L2 cache of target laptops | Batched path streams each weight row once per tile of 8 texts | 300 µs → 128 µs per text in-process |
