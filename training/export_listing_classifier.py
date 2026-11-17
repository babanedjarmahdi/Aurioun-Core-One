"""Export a trained terraflow-mlm listing classifier to the native Aurioun format.

    python training/export_listing_classifier.py \
        --artifacts <terraflow-mlm>/artifacts \
        --features-module <dir containing terraflow_mlm/features.py> \
        --data <terraflow-mlm>/data \
        --out experts/listing-classifier/2.0.0/model \
        --fixture experts-src/listing-classifier-native/tests/parity.jsonl

Needs torch, scikit-learn, joblib (the training environment). The output needs none of
them: `model.json` (featuriser config, vocabularies, labels, temperatures, tensor table)
and `weights.bin` (little-endian float32 tensors) are read by the Rust Expert.

The fixture holds reference probabilities computed here with PyTorch on the original
scikit-learn features; the native Expert's tests compare against it.
"""

import argparse
import hashlib
import json
import math
import os
import sys

import numpy as np


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--artifacts", required=True)
    ap.add_argument("--features-module", required=True, help="directory that contains terraflow_mlm/")
    ap.add_argument("--data", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--fixture", required=True)
    args = ap.parse_args()

    sys.path.insert(0, os.path.abspath(args.features_module))
    import joblib
    import torch
    from terraflow_mlm import features as F

    ckpt = torch.load(os.path.join(args.artifacts, "model.pt"), map_location="cpu", weights_only=True)
    labels = json.load(open(os.path.join(args.artifacts, "labels.json"), encoding="utf-8"))
    vec = joblib.load(os.path.join(args.artifacts, "vectorizer.joblib"))
    cfg, sd = ckpt["model_config"], ckpt["state_dict"]
    tasks = labels["tasks"]
    temps = labels["temperatures"]

    # ---- featuriser: check it is exactly the configuration the Rust code implements ----
    parts = dict(vec.transformer_list)
    char, word, lex = parts["char"], parts["word"], parts["lex"]
    expect = {
        "char": dict(analyzer="char_wb", ngram_range=(2, 5), sublinear_tf=True, norm="l2", use_idf=True),
        "word": dict(analyzer="word", ngram_range=(1, 2), sublinear_tf=True, norm="l2", use_idf=True,
                     token_pattern=r"(?u)\b[^\W\d_]\w*\b"),
    }
    for name, t in (("char", char), ("word", word)):
        for k, v in expect[name].items():
            got = getattr(t, k)
            if got != v:
                raise SystemExit(f"{name}.{k} = {got!r}; the native featuriser implements {v!r}")
        if t.preprocessor is not F.normalize_text:
            raise SystemExit(f"{name} uses an unexpected preprocessor")
    if [n for n, _ in vec.transformer_list] != ["char", "word", "lex"] or lex.weight != 1.0:
        raise SystemExit("unexpected FeatureUnion layout")

    def vocab(t):
        return {term: int(i) for term, i in t.vocabulary_.items()}

    dim = len(char.vocabulary_) + len(word.vocabulary_) + len(F.LEXICAL_PATTERNS)
    if dim != cfg["in_features"]:
        raise SystemExit(f"feature dim {dim} != model in_features {cfg['in_features']}")

    # ---- tensors, laid out for the native forward pass ----
    task_names = list(tasks)
    tensors = {
        "char_idf": char.idf_.astype(np.float32),
        "word_idf": word.idf_.astype(np.float32),
        # feature-major so a sparse input row adds contiguous slices
        "stem_t": sd["stem.weight"].numpy().T.copy(),
        "stem_b": sd["stem.bias"].numpy(),
        "out_norm_w": sd["out_norm.weight"].numpy(),
        "out_norm_b": sd["out_norm.bias"].numpy(),
        "wide_t": np.concatenate([sd[f"wide.{t}.weight"].numpy() for t in task_names], axis=0).T.copy(),
    }
    for i in range(cfg["n_blocks"]):
        for k in ("norm.weight", "norm.bias", "fc1.weight", "fc1.bias", "fc2.weight", "fc2.bias"):
            tensors[f"blocks.{i}.{k}"] = sd[f"blocks.{i}.{k}"].numpy()
    for t in task_names:
        tensors[f"head.{t}.w"] = sd[f"heads.{t}.weight"].numpy()
        tensors[f"head.{t}.b"] = sd[f"heads.{t}.bias"].numpy()

    os.makedirs(args.out, exist_ok=True)
    table, offset = [], 0
    with open(os.path.join(args.out, "weights.bin"), "wb") as f:
        for name, arr in tensors.items():
            a = np.ascontiguousarray(arr, dtype="<f4")
            f.write(a.tobytes())
            table.append({"name": name, "shape": list(a.shape), "offset": offset})
            offset += a.nbytes
    sha = hashlib.sha256(open(os.path.join(args.out, "weights.bin"), "rb").read()).hexdigest()
    meta = {
        "format": "aurioun-listing-classifier/1",
        "model_version": labels["model_version"],
        "architecture": {"hidden": cfg["hidden"], "n_blocks": cfg["n_blocks"], "layer_norm_eps": 1e-5,
                         "activation": "gelu-erf", "wide": True},
        "tasks": tasks,
        # JSON object key order is not guaranteed to survive a parser; this list is the
        # authoritative order of the heads and of the columns of `wide_t`.
        "task_order": task_names,
        "temperatures": temps,
        "abstain_threshold": labels["abstain_threshold"],
        "features": {
            "dim": dim,
            "char": {"ngram_min": 2, "ngram_max": 5, "vocabulary": vocab(char)},
            "word": {"ngram_min": 1, "ngram_max": 2, "vocabulary": vocab(word)},
            "lexical": [{"name": n, "pattern": p} for n, p in F.LEXICAL_PATTERNS],
        },
        "weights": {"file": "weights.bin", "dtype": "f32le", "sha256": sha, "bytes": offset, "tensors": table},
    }
    with open(os.path.join(args.out, "model.json"), "w", encoding="utf-8") as f:
        json.dump(meta, f, ensure_ascii=False)

    # ---- parity fixture: reference outputs from PyTorch on scikit-learn features ----
    from terraflow_mlm.model import ExportWrapper, MultiTaskNet

    net = MultiTaskNet(**cfg)
    net.load_state_dict(sd)
    wrapper = ExportWrapper(net, temps).eval()
    texts = []
    for name in ("test.jsonl", "locked_independent_benchmark_200.jsonl"):
        with open(os.path.join(args.data, name), encoding="utf-8") as f:
            texts += [json.loads(l)["input_text"] for l in f if l.strip()]
    texts += [
        "", "   ", "Appartement F3 à louer 80m2", "VILLA R+2 avec piscine", "١٢٣ مســـاحة شقّة",
        "x" * 3000, "🙂 émoji ç ñ", "شقة\tF4\n\nللكراء", "terrain_à-vendre 300m²",
    ]
    X = vec.transform(texts).toarray().astype(np.float32)
    with torch.no_grad():
        probs = [p.numpy() for p in wrapper(torch.from_numpy(X))]
    os.makedirs(os.path.dirname(os.path.abspath(args.fixture)), exist_ok=True)
    with open(args.fixture, "w", encoding="utf-8") as f:
        for i, t in enumerate(texts):
            nz = np.nonzero(X[i])[0]
            f.write(json.dumps({
                "text": t,
                "features": {"idx": nz.tolist(), "val": [round(float(v), 7) for v in X[i][nz]]},
                "probs": {task: [round(float(v), 7) for v in probs[j][i]] for j, task in enumerate(task_names)},
            }, ensure_ascii=False) + "\n")
    print(json.dumps({"out": args.out, "weights_mb": round(offset / 2**20, 2), "dim": dim,
                      "fixture_rows": len(texts), "sha256": sha[:16]}))


if __name__ == "__main__":
    main()
