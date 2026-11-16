# Audit of the existing project (Phase 1)

Scope: the TerraFlow monorepo's intelligence code (`packages/intelligence-core`,
`model-runtime`, `mlm`, `semantic-engine`, `language-foundation`, `training-engine`,
`evaluation-engine`, `plugins/`, `models/`, `training/`). A code graph was built with
graphify (4,554 nodes, 12,427 edges; code only, the 68 documents were not extracted) and
queried to find the modules below; the findings were then confirmed by reading the code.

## Reusable

| Component | Verdict |
| --- | --- |
| Rule-based listing extractor (`packages/mlm/src/runtime.js` + `shared`, `language-foundation`) | Works, tested. Wrapped as the `listing-rules` Expert. |
| Trained listing classifier (rebuilt in the `terraflow-mlm` repo) | Works, tested, honestly evaluated. Wrapped as the `listing-classifier` Expert. |
| Confidence scorer, Arabic normalisation, geo gazetteer | Small, dependency-free, reusable as Core logic or Expert internals. |
| Training/evaluation code in `terraflow-mlm` | Reusable as the first training backend. |

## Not reusable as-is

| Finding | Evidence |
| --- | --- |
| The "model manager" never runs a model; "loaded" means the file exists | `intelligence-core/src/model-manager.js:124` (`fs.existsSync`) |
| Speech, OCR, vision and video "experts" return canned text unless the caller supplies the answer | `intelligence-core/src/multimodal-coordinator.js:79,150,199-200` (`mockTranscript`, default strings, `mockObjects`) |
| Most model files are placeholders far smaller than their manifest entries | `models/asr/whisper_tiny_multilingual_int8.onnx` is 82 KB (manifest: 76.5 MB); OCR 25 KB; vision 7 KB |
| Everything is in-process JavaScript in one Node runtime | A failing component takes the engine down; no isolation, no per-component resource accounting |
| Component wiring is by direct import and hard-coded paths | `mlm/src/runtime.js` hard-coded `../.venv/Scripts/python.exe`; plugins imported by package name |
| No install / version / rollback concept | Components are directories in a workspace |
| Reported metrics and hardware claims were not trustworthy | See the `terraflow-mlm` README, "What was wrong with the original" |

## Consequence for Aurioun Core One

Only two capabilities exist that actually execute: rule extraction and listing
classification. Aurioun Core One starts with those two as real Experts and treats OCR, ASR,
TTS, vision and video as **not present**, rather than carrying the placeholders forward.
