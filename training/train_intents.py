"""Train the intent head on top of the (pruned) multilingual encoder, then export the
whole text-encoder Expert.

    python training/train_intents.py --model models-src/paraphrase-multilingual-MiniLM-L12-v2 \
        --keep 25000 --out experts/text-encoder/1.0.0/model \
        --fixture experts-src/text-encoder-native/tests/parity.jsonl

The encoder stays frozen (its cross-lingual knowledge is the point); only a linear
softmax head is trained on L2-normalised sentence embeddings. Evaluation:

  heldout_handwritten   training/intent_test_handwritten.jsonl, never trained on
  validation            20% of the training examples (stratified), for calibration
  cross_lingual         head trained on Arabic examples only, scored on French and
                        English hand-written sentences: does understanding transfer?
"""

import argparse
import base64
import collections
import hashlib
import json
import os
import random
import sys

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import aurioun_encoder as E  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))


def train_head(X, y, n_classes, epochs=300, wd=1e-3, lr=0.5, seed=0):
    import torch

    torch.manual_seed(seed)
    Xt, yt = torch.from_numpy(X), torch.from_numpy(y)
    counts = np.bincount(y, minlength=n_classes).astype(np.float32)
    cw = torch.from_numpy(np.where(counts > 0, len(y) / (n_classes * np.maximum(counts, 1)), 0).astype(np.float32))
    W = torch.zeros(n_classes, X.shape[1], requires_grad=True)
    b = torch.zeros(n_classes, requires_grad=True)
    opt = torch.optim.LBFGS([W, b], lr=lr, max_iter=epochs)

    def closure():
        opt.zero_grad()
        logits = Xt @ W.T + b
        loss = torch.nn.functional.cross_entropy(logits * 20.0, yt, weight=cw) + wd * (W ** 2).sum()
        loss.backward()
        return loss

    opt.step(closure)
    # the factor 20 lets a linear head on unit-norm vectors reach confident logits
    return (W.detach().numpy() * 20.0).astype(np.float32), (b.detach().numpy() * 20.0).astype(np.float32)


def fit_temperature(logits, y):
    import torch

    z, t = torch.from_numpy(logits).double(), torch.from_numpy(y)
    lt = torch.zeros(1, dtype=torch.double, requires_grad=True)
    opt = torch.optim.LBFGS([lt], lr=0.1, max_iter=100)

    def closure():
        opt.zero_grad()
        loss = torch.nn.functional.cross_entropy(z / lt.exp(), t)
        loss.backward()
        return loss

    opt.step(closure)
    return float(min(max(lt.exp().item(), 0.05), 20.0))


def softmax(z):
    z = z - z.max(1, keepdims=True)
    e = np.exp(z)
    return e / e.sum(1, keepdims=True)


def score(probs, y, labels, langs=None):
    pred = probs.argmax(1)
    out = {"n": int(len(y)), "accuracy": round(float((pred == y).mean()), 4)}
    per = {}
    for i, l in enumerate(labels):
        m = y == i
        if m.any():
            per[l] = round(float((pred[m] == i).mean()), 4)
    out["per_intent_recall"] = per
    if langs is not None:
        out["per_language"] = {lg: round(float((pred[np.array(langs) == lg] == y[np.array(langs) == lg]).mean()), 4)
                               for lg in sorted(set(langs))}
    conf = probs.max(1)
    out["mean_confidence_correct"] = round(float(conf[pred == y].mean()), 4) if (pred == y).any() else None
    out["mean_confidence_wrong"] = round(float(conf[pred != y].mean()), 4) if (pred != y).any() else None
    out["errors"] = [[int(i), labels[int(pred[i])], labels[int(y[i])]] for i in np.where(pred != y)[0][:20]]
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--keep", type=int, required=True, help="pruned vocabulary size (top pieces); 0 = all ar/fr/en pieces")
    ap.add_argument("--intents", default=os.path.join(HERE, "data", "intents.jsonl"))
    ap.add_argument("--test", default=os.path.join(HERE, "intent_test_handwritten.jsonl"), help="development set (errors were inspected)")
    ap.add_argument("--frozen", default=os.path.join(HERE, "intent_test2_frozen.jsonl"), help="final test set, written before tuning")
    ap.add_argument("--extra-test", action="append", default=[], help="further test sets to score with the exported head")
    ap.add_argument("--out", required=True)
    ap.add_argument("--fixture", required=True)
    ap.add_argument("--max-tokens", type=int, default=128)
    args = ap.parse_args()
    import torch

    torch.set_num_threads(max(1, os.cpu_count() // 2))
    full_tok = E.Tokenizer.from_tokenizer_json(os.path.join(args.model, "tokenizer.json"))
    w = E.strip_prefix(E.load_safetensors(os.path.join(args.model, "model.safetensors")))
    keep = E.prune_vocab(full_tok, args.keep if args.keep > 0 else 10**9)
    tok = E.pruned_tokenizer(full_tok, keep)
    w = dict(w)
    word = np.ascontiguousarray(w["embeddings.word_embeddings.weight"][keep])
    # The word table is ~2/3 of the model: store it as int8 with one scale per row.
    # Everything below (training, metrics, fixture) uses the dequantised table, so the
    # numbers describe exactly what the native Expert runs.
    word_scale = (np.abs(word).max(axis=1) / 127.0).astype(np.float32)
    word_scale[word_scale == 0] = 1.0
    word_q = np.clip(np.round(word / word_scale[:, None]), -127, 127).astype(np.int8)
    w["embeddings.word_embeddings.weight"] = (word_q.astype(np.float32) * word_scale[:, None]).astype(np.float32)
    enc = E.build_torch_encoder(w).eval()

    def emb(texts):
        e = E.embed(enc, tok, texts, max_tokens=args.max_tokens)
        return (e / np.linalg.norm(e, axis=1, keepdims=True)).astype(np.float32)

    data = [json.loads(l) for l in open(args.intents, encoding="utf-8")]
    test = [json.loads(l) for l in open(args.test, encoding="utf-8")]
    labels = sorted({d["intent"] for d in data})
    li = {l: i for i, l in enumerate(labels)}
    # stratified 80/20 split by hash of the text (deterministic)
    is_val = np.array([int(hashlib.sha256(d["text"].encode()).hexdigest(), 16) % 5 == 0 for d in data])
    X = emb([d["text"] for d in data])
    y = np.array([li[d["intent"]] for d in data])
    Xte = emb([t["text"] for t in test])
    yte = np.array([li[t["intent"]] for t in test])

    W, b = train_head(X[~is_val], y[~is_val], len(labels))
    T = fit_temperature(X[is_val] @ W.T + b, y[is_val])
    val = score(softmax((X[is_val] @ W.T + b) / T), y[is_val], labels)

    # cross-lingual transfer: Arabic-only training, French/English evaluation
    ar = np.array([d["lang"] == "ar" for d in data])
    Wa, ba = train_head(X[ar], y[ar], len(labels))
    nonar = np.array([t["lang"] in ("fr", "en") for t in test])
    cross = score(softmax(Xte[nonar] @ Wa.T + ba), yte[nonar], labels, [t["lang"] for t in test if t["lang"] in ("fr", "en")])
    cross.pop("errors")
    # final head on all training data, same temperature. The dev and test scores below
    # are computed with THIS head, the one that is exported (until 2026-11-18 they came
    # from the 80% head used for validation, which is not the shipped model).
    W, b = train_head(X, y, len(labels))
    held = score(softmax((Xte @ W.T + b) / T), yte, labels, [t["lang"] for t in test])
    for e in held["errors"]:
        e.append(test[e[0]]["text"])
    frozen = [json.loads(l) for l in open(args.frozen, encoding="utf-8")]
    Xfz = emb([t["text"] for t in frozen])
    yfz = np.array([li[t["intent"]] for t in frozen])
    fz = score(softmax((Xfz @ W.T + b) / T), yfz, labels, [t["lang"] for t in frozen])
    for e in fz["errors"]:
        e.append(frozen[e[0]]["text"])
    extra = {}
    for path in args.extra_test:
        rows = [json.loads(l) for l in open(path, encoding="utf-8") if l.strip()]
        r = score(softmax((emb([t["text"] for t in rows]) @ W.T + b) / T), np.array([li[t["intent"]] for t in rows]), labels, [t["lang"] for t in rows])
        for e in r["errors"]:
            e.append(rows[e[0]]["text"])
        extra[os.path.basename(path)] = r
    metrics = {"labels": labels, "train_examples": int(len(y)), "temperature": round(T, 4), "validation": val,
               "dev_handwritten": held, "frozen_test": fz, "extra_tests": extra, "cross_lingual_arabic_only_training": cross,
               "train_by_lang": collections.Counter(d["lang"] for d in data)}
    print(json.dumps({k: v for k, v in metrics.items() if k != "labels"}, ensure_ascii=False, indent=1, default=dict))

    # ---------------- export the Expert's model files
    os.makedirs(args.out, exist_ok=True)
    tensors = {"emb.word.scale": word_scale, "emb.pos": w["embeddings.position_embeddings.weight"],
               "emb.type0": w["embeddings.token_type_embeddings.weight"][0], "emb.ln.w": w["embeddings.LayerNorm.weight"],
               "emb.ln.b": w["embeddings.LayerNorm.bias"]}
    names = {"q": "attention.self.query", "k": "attention.self.key", "v": "attention.self.value", "o": "attention.output.dense",
             "ln1": "attention.output.LayerNorm", "ffn_in": "intermediate.dense", "ffn_out": "output.dense", "ln2": "output.LayerNorm"}
    n_layers = len({k.split(".")[2] for k in w if k.startswith("encoder.layer.")})
    for i in range(n_layers):
        for short, long in names.items():
            tensors[f"layer.{i}.{short}.w"] = w[f"encoder.layer.{i}.{long}.weight"]
            tensors[f"layer.{i}.{short}.b"] = w[f"encoder.layer.{i}.{long}.bias"]
    tensors["intent.w"], tensors["intent.b"] = W, b
    # Layout: all f32 tensors, then all int8 tensors. Offsets are relative to each region.
    table, offset = [], 0
    with open(os.path.join(args.out, "weights.bin"), "wb") as f:
        for name, arr in tensors.items():
            a = np.ascontiguousarray(arr, dtype="<f4")
            f.write(a.tobytes())
            table.append({"name": name, "shape": list(a.shape), "offset": offset, "dtype": "f32"})
            offset += a.nbytes
        f32_bytes = offset
        f.write(word_q.tobytes())
        table.append({"name": "emb.word.q", "shape": list(word_q.shape), "offset": 0, "dtype": "i8"})
        offset += word_q.nbytes
    cfg = json.load(open(os.path.join(args.model, "config.json")))
    blob = open(os.path.join(args.model, "tokenizer.json"), encoding="utf-8").read()
    charsmap = json.loads(blob)["normalizer"]["precompiled_charsmap"]
    base64.b64decode(charsmap)  # validate
    meta = {
        "format": "aurioun-text-encoder/1",
        "model_version": f"minilm-l12-arfren-{len(keep)}v-intents-{hashlib.sha256(W.tobytes()).hexdigest()[:8]}",
        "source": "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2 (Apache-2.0), vocabulary pruned to Arabic/French/English",
        "architecture": {"hidden": cfg["hidden_size"], "layers": cfg["num_hidden_layers"], "heads": cfg["num_attention_heads"],
                         "intermediate": cfg["intermediate_size"], "eps": cfg["layer_norm_eps"],
                         "max_positions": cfg["max_position_embeddings"], "max_tokens": args.max_tokens},
        "tokenizer": {"pieces": tok.pieces, "scores": tok.scores, "unk_id": tok.unk_id, "bos_id": tok.bos_id, "eos_id": tok.eos_id,
                      "pad_id": tok.pad_id, "unk_score": tok.unk_score, "charsmap": charsmap},
        "intents": {"labels": labels, "temperature": T},
        "weights": {"file": "weights.bin", "dtype": "mixed-le", "bytes": offset, "f32_bytes": f32_bytes, "i8_bytes": offset - f32_bytes, "tensors": table},
    }
    json.dump(meta, open(os.path.join(args.out, "model.json"), "w", encoding="utf-8"), ensure_ascii=False)
    json.dump(metrics, open(os.path.join(args.out, "..", "training_metrics.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1, default=dict)

    # ---------------- parity fixture for the Rust implementation
    rng = random.Random(1)
    sample = [t["text"] for t in test] + [d["text"] for d in rng.sample(data, 60)] + [
        "", "   ", "ﻻ ١٢٣ Ｆ３", "x" * 2000, "🙂 émoji ç ñ ß 漢字", "شقة\tF3\n\nللكراء", "R+1, F4, 80m², 3.5 milliards"]
    raw = E.embed(enc, tok, sample, max_tokens=args.max_tokens)
    os.makedirs(os.path.dirname(os.path.abspath(args.fixture)), exist_ok=True)
    with open(args.fixture, "w", encoding="utf-8") as f:
        for t, r in zip(sample, raw):
            n = r / np.linalg.norm(r)
            p = softmax(((n @ W.T + b) / T)[None])[0]
            f.write(json.dumps({"text": t, "ids": tok.encode(t, args.max_tokens), "embedding": [round(float(v), 6) for v in r],
                                "intent_probs": [round(float(v), 6) for v in p]}, ensure_ascii=False) + "\n")
    print(json.dumps({"exported": args.out, "weights_mb": round(offset / 2**20, 1), "vocab": len(keep), "fixture_rows": len(sample)}))


if __name__ == "__main__":
    main()
