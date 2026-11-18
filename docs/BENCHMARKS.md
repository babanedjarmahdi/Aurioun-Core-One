# Benchmark report

All figures were measured on the development machine only:

- Intel i5-12400F (6 cores / 12 threads; SSE2 … AVX2, FMA; no AVX-512)
- 16 GB RAM, Windows 11 Pro 26200
- CPU only

Raw results are in `benchmarks/results/this-machine/`. Single runs, not averaged across
runs. This CPU is far faster than either target laptop, so these numbers say nothing
about Machine A or B; the procedure to measure them is in `docs/COMPATIBILITY.md`.

## 1. Core alone

| Metric | Value | Source |
| --- | --- | --- |
| Binary size | 1.1 MB | `system.json` |
| Process start → API answering | 31 ms | `system.json` |
| Idle resident memory (no Experts running) | 6.2 MB | `system.json` |
| Idle CPU over 10 s | 0.0% of one core | `system.json` |
| Calculation request, warm, p50 / p95 | 0.9 / 15.8 ms | `system.json` |
| Memory recall, warm, p50 / p95 | 1.0 / 15.9 ms | `system.json` |
| Modules loaded by the Core process | 13, none GPU / Ollama / Hermes / Python / ONNX | `system.json` |

The ~15 ms p95 appears on every request type and probably comes from the Windows timer
tick on the HTTP path; not investigated (see STATUS.md).

## 2. Each Expert through the process boundary

From `tools/conformance/acp_check.py`; latency is per call; 200 iterations after 10
warm-up calls.

| Expert | Checks | Start→hello | Idle | Load | Loaded | 1 text p50 / p95 | 32 texts p50 | Texts/s (32) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| listing-classifier 2.0.0 native, AVX2+FMA | 19/19 | 55 ms* | 4.8 MB | 12 ms | 22.3 MB | 0.27 / 0.52 ms | 4.6 ms | 6,772 |
| listing-classifier 2.0.0 native, AVX forced | 19/19 | 9 ms | 4.8 MB | 12 ms | 22.5 MB | 0.37 / 0.78 ms | 4.9 ms | 6,452 |
| listing-classifier 2.0.0 native, SSE2 forced | 19/19 | 11 ms | 4.8 MB | 13 ms | 22.4 MB | 0.38 / 0.85 ms | 6.2 ms | 5,022 |
| listing-classifier 1.0.0 Python INT8, 1 thread | 19/19 | 75 ms | 15.2 MB | 3,069 ms | 138.7 MB | 1.81 / 2.57 ms | 6.0 ms | 5,204 |
| listing-rules 2.0.0 native (2026-11-18) | 19/19 | 14 ms** | 5.2 MB | 32 ms | 11.8 MB | 0.10 / 0.14 ms | 0.69 ms | 45,047 |
| listing-rules 1.1.0 Node (2026-11-18) | 19/19 | 47 ms | 36.6 MB | 20 ms | 56.1 MB | 0.25 ms | — | 7,261 |
| listing-rules 1.0.0 Node | 19/19 | 54 ms | 50.2 MB | 27 ms | 64.5 MB | 0.23 / 0.37 ms | 4.8 ms | 6,523 |

\* First run after a rebuild (cold file cache); the other two native rows show the warm
figure. \*\* Warm; the first start of a new binary measured 72 ms (the binary is scanned on
first use). The native rule Expert's load (32 ms) is the compilation of its ~40 regular
expressions with Unicode letter classes; its first request takes 1.5 ms against 34 ms for
Node.

Other Python 1.0.0 variants (`listing-classifier-*.json`):

- FP32 is 1.5× slower than INT8 at batch 1 (2.69 vs 1.68 ms).
- 4 ONNX threads gave no gain over 1.

## 3. Where the Python classifier spent its resources

From `classifier-profile-run2.json` and `classifier-profile-blas1.json`.

| Step | Time | Working set | Committed |
| --- | --- | --- | --- |
| import numpy | 213 ms | +12 MB | +364 MB (BLAS thread buffers) |
| import scipy.sparse | 463 ms | +19 MB | +15 MB |
| import scikit-learn | 1,579 ms | +63 MB | +407 MB |
| import onnxruntime | 108 ms | +18 MB | +13 MB |
| vocabularies + model + first inference | 48 ms | +12 MB | +8 MB |
| **total** | 2.7 s | 151 MB | 827 MB → **119 MB with `OPENBLAS_NUM_THREADS=1`** |

TF-IDF featurisation cost 1.34 ms per text in scikit-learn. The native featuriser takes
15–18 µs and produces identical features (`features_match_scikit_learn` test).

## 4a. Text encoder (2026-11-18)

Two changes, both with unchanged parity against the Python reference (min cosine 1.000000,
max probability difference 4.5e-6, 0 changed intents at SSE2, AVX and AVX2+FMA):
register-blocked matrix tiles (4 weight rows x 3 inputs with FMA, x 2 without), and a
persistent thread pool that splits each matrix product by output rows and attention by
head (identical results for any thread count; chunks are claimed dynamically, so a late or
pre-empted thread does not hold up the sentence).

In process, ms per sentence (`examples/encoder_bench.rs`, i5-12400F):

| Kernel / threads | 4 tokens | 11 | 26 | 45 | 62 |
| --- | --- | --- | --- | --- | --- |
| AVX2+FMA, before | 8.0 | 14.6 | 33.0 | 62.6 | 82.3 |
| AVX2+FMA, tiles, 1 thread | 5.6 | 8.9 | 18.3 | 34.5 | 52.8 |
| AVX2+FMA, tiles, 4 threads | 3.3 | 4.3 | 7.3 | 13.4 | 20.7 |
| AVX (i3 2nd gen class), 4 threads | 3.3 | 4.4 | 9.0 | 16.2 | 23.8 |
| SSE2, 4 threads | 3.7 | 6.8 | 13.1 | 23.3 | 34.1 |

Short sentences are limited by reading the 85 MB of layer weights once per sentence, not
by arithmetic. Through the protocol (`text-encoder-1.1.0-t1.json`, `-t4.json`): one
sentence p50 29.4 ms before, 20.4 ms with 1 thread, 9.2 ms with 4; 50 / 76 / 174 texts/s at
batch 32; memory unchanged (140 MB). Through the Core: a question that goes to the intent
model 23.1 -> 11.1 ms p50, memory recall 6.1 -> 4.2 ms. With 12 busy processes competing
for the CPU, 4 threads stayed no worse than 1 (question p50 69 vs 80 ms).

The laptops are what matter: an i3 2nd gen has 2 cores (4 threads) and AVX only, so expect
less from threads there. `benchmarks/run-on-this-machine.ps1` measures it.

## 4. Native classifier, in process (`examples/bench.rs`)

| Change | Network time per text |
| --- | --- |
| First version: auto-vectorised dot products, f64 GELU | 300 µs |
| 32-lane accumulators | 210 µs |
| Explicit SIMD kernels | ~230 µs; this showed the dot product was not the bottleneck |
| Kernel-level timing: GELU 86 µs, all six 512×512 products 63 µs | — |
| f32 rational `erf` | GELU 1.3 µs; network 150–190 µs single |
| Batched path, tiles of 8 | 128 µs per text, including featurisation |

## 5. Whole system (`tools/bench/system_bench.py`)

The same Core in both columns; only the active classifier version differs.

| Metric | Python classifier 1.0.0 | Native classifier 2.0.0 |
| --- | --- | --- |
| First listing request (both Experts cold) | 3,278 ms | 121 ms |
| Warm listing request p50 / p95 | 3.8 / 27.6 ms | 2.3 / 25.5 ms |
| Memory: Core + both Experts, whole process trees | 225 MB | 104 MB |
| Throughput, 1 / 2 / 4 / 8 client threads (req/s) | 91 / 148 / 272 / 435 | 121 / 237 / 632 / 1,202 |
| Classifier killed externally: next 3 requests | partial, ok (2.5 s restart), ok | partial, ok (49 ms restart), ok |
| Soak: 3,000 requests | 0 failed; 226.5 → 227.2 MB | 0 failed; 104.1 → 105.3 MB |
| Budget too small for both Experts (forced eviction each request) | 2,736 ms/request p50, 111 evictions | 174 ms/request p50, 111 evictions |

### Current system (2026-11-18): rules 2.0.0 and classifier 2.1.0 native, text-encoder 1.1.0

| Metric | Value |
| --- | --- |
| First listing request (Experts cold) | 74 ms |
| Warm listing request p50 / p95 | 1.7 / 25.4 ms (25.1 ms p50 before clear listings skipped the intent model) |
| Warm calculation / memory recall p50 | 0.6 / 8.3 ms (recall embeds the question) |
| Memory: Core + three Experts, whole process trees | 210.6 MB (text-encoder 146.5, classifier 36.8, rules 19.2, Core 8.0) |
| Throughput, 1 / 2 / 4 / 8 client threads (req/s) | 149 / 288 / 739 / 1,013 |
| Classifier killed externally: next 3 requests | partial, ok (43 ms restart), ok |
| Soak: 3,000 requests | 0 failed in 19.7 s (92.9 s before); 210.5 → 211.2 MB |
| Budget 35 MB, too small for rules + classifier (eviction on most requests) | 129 ms/request p50, 99 evictions; the encoder (140 MB) is not usable under that budget |

p95 values near 25 ms on every request type have been there since the first benchmark
(15.6 ms is the Windows timer tick); not investigated.

The soak runs show about 1 MB of growth over 3,000 requests in both configurations. That
is not proof of a leak and not proof of its absence; a longer run would be needed.
