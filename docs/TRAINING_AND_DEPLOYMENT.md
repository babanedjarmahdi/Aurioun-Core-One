# Training and model deployment

Training and inference are separate on purpose. Training environments can be heavy
(PyTorch, scikit-learn, GPU drivers); the production path is the Core plus Expert
packages, and needs none of that.

```
training environment (any)         exporter (training/)             Expert package
──────────────────────────         ────────────────────             ──────────────
terraflow-mlm repo:                export_listing_classifier.py     experts/listing-classifier/2.0.0/
  model.pt, vectorizer.joblib  ──>   checks featuriser config   ──>   model/model.json  (vocab, idf,
  labels.json                        writes f32 tensors                lexical patterns, labels,
                                     writes a parity fixture           temperatures, tensor table)
                                                                     model/weights.bin (f32 LE)
```

## Steps to ship a newly trained listing classifier

1. Train in the `terraflow-mlm` repository (it does leakage-safe splits, calibration and
   evaluation, and writes `artifacts/`).
2. Export into a new version directory:

   ```bash
   python training/export_listing_classifier.py --artifacts <terraflow-mlm>/artifacts --features-module <terraflow-mlm>/src --data <terraflow-mlm>/data --out experts/listing-classifier/2.1.0/model --fixture experts-src/listing-classifier-native/tests/parity.jsonl
   ```

   Run this with the training environment's Python (it needs torch and joblib). The
   exporter refuses a featuriser configuration the native code does not implement.

3. Copy `component.json` and `bin/` from 2.0.0 into 2.1.0, set `"version": "2.1.0"`.
4. Verify:
   - `cargo test --release -p listing-classifier-native` checks the native output
     against the new fixture;
   - `acp_check.py` checks the protocol and measures it.
5. Install and activate it through the API or CLI. If anything is wrong,
   `aurioun rollback listing-classifier`.

`model.json` is plain JSON and `weights.bin` is raw floats, so nothing executable is
loaded from a model package (unlike the pickle in 1.0.0).

## Other Expert types

There is no single training pipeline, because Experts differ. The contract is only the
Expert package. A new model type needs:

- its own exporter that writes files its Expert can read;
- the Expert program itself;
- a parity or accuracy test.

The training backend is not yet packaged as a component (`kind: training-backend` is
reserved in the schema).

## Rollback and reproducibility

- Each version directory is immutable once installed; `ACTIVE` selects one.
- `model.json` records the source `model_version` and `weights.sha256`.
- The parity fixture pins the expected outputs for 433 texts.
