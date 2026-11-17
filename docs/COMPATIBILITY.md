# CPU compatibility report

## What the code requires

| Requirement | Core | Native classifier | Rule Expert |
| --- | --- | --- | --- |
| Instruction set (compile target) | baseline x86-64 (SSE2) | baseline x86-64 (SSE2) | Node runtime |
| Optional, detected at runtime | none | AVX (8-wide), AVX2+FMA | — |
| Operating system | Windows 10/11 (Rust ≥ 1.78 dropped Windows 7/8) | same | Node 18+ needs Windows 10/11 |
| GPU | never | never | never |

No code path assumes AVX, AVX2 or AVX-512. The native classifier's SSE2, AVX and
AVX2+FMA kernels give the same predictions on all 433 parity texts (largest probability
difference 4.2e-7 at every level). They were tested by forcing each level on this
machine with `AURIOUN_KERNELS`.

## Target machines

What their CPU generation implies is listed below. **None of it has been measured**; the
probe will confirm it.

| | Machine A: Core i5 6th gen HQ (Skylake) | Machine B: Core i3 2nd gen (Sandy Bridge) |
| --- | --- | --- |
| Expected instruction sets | SSE4.2, AVX, AVX2, FMA | SSE4.2, AVX; **no AVX2, no FMA** |
| Kernel the classifier will choose | AVX2+FMA | AVX |
| Expected cores / threads | 4 / 8 (HQ = quad core) | 2 / 4 |
| Expected concern | none known | Windows version (must be 10/11); RAM (often 4 GB) |
| Status | **not measured** | **not measured** |

## Procedure (both machines)

1. On the development machine:

   ```bash
   powershell -ExecutionPolicy Bypass -File build.ps1 -Package
   ```

   Copy `dist/aurioun-core-one.zip` to the laptop and unzip it.

2. On the laptop, install Node 18+ and Python 3.10+ if missing, then from the unzipped
   folder:

   ```bash
   powershell -ExecutionPolicy Bypass -File benchmarks/run-on-this-machine.ps1 -Label machine-a
   ```

   For Machine B, use `-Label machine-b -Quick`. Add `-IncludePython` to also measure
   the Python classifier for comparison; this needs pip internet access.

3. Copy `benchmarks/results/<label>/` back.

The run records, without estimating anything:

- `hardware.json`: CPU name, cores, RAM, OS; instruction sets as reported by Windows.
- `cpuid.json`: the Core's own CPUID view.
- `diagnose.json`: every component started, loaded and health-checked.
- `listing-*.json`: per-Expert conformance, latency and memory, with the native classifier
  at auto, AVX-forced and SSE2-forced kernels.
- `system.json`: startup, idle, latency, concurrency, crash recovery, soak and memory
  pressure.

If a component reports `usable: false` in `diagnose.json`, its `problems` field says why
(for example a missing CPU feature, a missing runtime, or memory over budget).
