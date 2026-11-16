# Aurioun Core One

A small, CPU-first intelligence core that understands a request, plans it and delegates the
specialised work to independently installable Experts.

**Current state: the component contract and two working Experts exist and are measured; the
native Core itself is not built yet.** Read `STATUS.md` first.

## Layout

```
spec/                 component manifest schema + ACP v1 protocol
experts/<id>/<ver>/   installable Experts (manifest, code, model)
  listing-classifier  Python + ONNX Runtime: property type / status / deed type
  listing-rules       Node: area, price, phone, location, deed, property type
tools/conformance/    protocol checker + micro-benchmark (Python standard library only)
tools/probe/          hardware and instruction-set probe (PowerShell, installs nothing)
benchmarks/           laptop procedure and measured results
docs/                 AUDIT, ARCHITECTURE, INTEGRATIONS (Ollama / Hermes)
core/ adapters/ training/ config/   reserved; empty until the Core is built
```

This project does not reference any path inside the original TerraFlow repository.

## Run what exists

Requirements: Python 3.10+, Node 18+.

```bash
python -m venv .venv-experts
```

```bash
.venv-experts/Scripts/python.exe -m pip install numpy scipy scikit-learn joblib onnxruntime
```

Check and benchmark the rule Expert:

```bash
.venv-experts/Scripts/python.exe tools/conformance/acp_check.py experts/listing-rules/1.0.0
```

Check and benchmark the classifier Expert (the `--python` path must be absolute):

```bash
.venv-experts/Scripts/python.exe tools/conformance/acp_check.py experts/listing-classifier/1.0.0 --python "%CD%/.venv-experts/Scripts/python.exe"
```

Probe this machine's CPU features:

```bash
powershell -ExecutionPolicy Bypass -File tools/probe/cpu-probe.ps1 -Label this-machine
```

Full procedure for a target laptop (probe + all benchmarks, results under
`benchmarks/results/<label>/`):

```bash
powershell -ExecutionPolicy Bypass -File benchmarks/run-on-this-machine.ps1 -Label machine-a
```

## Talk to an Expert by hand

```bash
echo {"id":1,"op":"invoke","capability":"listing.extract","input":{"texts":["Appartement F3 a louer 80m2"]}} | node experts/listing-rules/1.0.0/server.mjs
```

## Writing an Expert

1. Create `experts/<id>/<version>/component.json` following `spec/component.schema.json`.
2. Implement the six operations in `spec/PROTOCOL.md` in any language.
3. Run `tools/conformance/acp_check.py` on the directory until every check passes, then
   copy the measured memory figures into the manifest and set `"measured": true`.

The conformance tool currently sends listing texts as sample input, so it fits text Experts
with a `{"texts": [...]}` input; other input shapes need their own samples.
