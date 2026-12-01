# Dependency inventory

## Production path (what runs on a target laptop)

| Piece | Dependencies | Size on disk |
| --- | --- | --- |
| `aurioun.exe` (Core) | Rust crates `serde`, `serde_json` (compiled in); Windows `kernel32` | 1.1 MB |
| `listing-classifier` 2.0.0 | Rust crates `serde_json`, `regex` (compiled in); model files | 1.7 MB binary + 15.2 MB weights + 0.1 MB model.json |
| `listing-rules` 2.1.0 | Rust crates `serde_json`, `regex` (compiled in); `model/places.json` built by `training/build_places.py` from the official list of wilayas and communes (github.com/othmanus/algeria-cities, `json/algeria_cities.json`, downloaded 2026-11-18, sha256 bfac0ec8…b437, no license file) | 1.7 MB binary + 0.2 MB places |
| `listing-rules` 2.0.0 | as 2.1.0, without the place table (exact port of the JavaScript rules) | 1.7 MB binary |
| `text-encoder` 1.1.0 | Rust crates `serde_json` (compiled in); model files | 1.7 MB binary + 121 MB weights + 3.9 MB model.json |

No Python, no Node, no ONNX Runtime, no GPU driver, no network access.

## Optional

| Piece | Dependencies | Why optional |
| --- | --- | --- |
| `listing-classifier` 1.0.0 | Python ≥ 3.10, numpy, scipy, scikit-learn, joblib, onnxruntime | Kept for comparison and rollback; 2.0.0 gives identical predictions |
| `listing-rules` 1.0.0 / 1.1.0 | Node.js ≥ 18 | Kept for rollback and as the parity reference of 2.0.0 |
| Benchmark and conformance tools | Python ≥ 3.10, standard library only | Measuring, not running |
| Hermes Agent | its own installation and model provider | Agent front end via MCP |
| Ollama | its own installation and models | Not integrated (designed only) |
| `llm-local` 1.0.0 (language model) | llama.cpp server `b12521`: CPU `llama-b12521-bin-win-cpu-x64.zip` (MIT, 25.6 MB, sha256 bd4e093b…653e), plus optional NVIDIA CUDA 13.5 runtime `llama-b12521-bin-win-cuda-13.5-x64.zip` (218.3 MB, sha256 5ff596e1…6cdd) + `cudart-llama-bin-win-cuda-13.5-x64.zip` (406.6 MB, sha256 c2bf4cc2…9cba) pulled automatically when an NVIDIA GPU is detected (`language_model.gpu = "auto"`), and one GGUF model from `config/models.json`; downloaded on the target machine by `aurioun models pull` with `curl.exe` and unpacked with `tar.exe` (both ship with Windows 10+), each checked against the catalog SHA-256 | Optional: without a model, unknown requests are answered `abstained` |

## Build and training

| Purpose | Dependencies |
| --- | --- |
| Build | Rust stable (tested 1.100.0, `x86_64-pc-windows-gnu`, self-contained linker, no Visual Studio) |
| Rule Expert tests | Rust (2.0.0 parity tests); Node ≥ 18 only for the JavaScript versions and for regenerating parity references |
| Exporting a trained classifier | the training environment: Python, torch, scikit-learn, joblib |

Exact crate versions are pinned in `Cargo.lock`.
