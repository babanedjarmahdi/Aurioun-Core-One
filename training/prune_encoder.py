"""Measure how far the multilingual encoder can be cut down to Arabic, French and English.

    python training/prune_encoder.py --model models-src/paraphrase-multilingual-MiniLM-L12-v2 \
        --corpus training/data/intents.jsonl --out training/data/prune_report.json

For each candidate vocabulary size it reports, against the unpruned model:
  - cosine similarity of sentence embeddings (mean / 1st percentile / min) on real sentences
  - cross-lingual retrieval accuracy on hand-written ar/fr/en triples
  - tokens per sentence and parameter count
"""

import argparse
import json
import os
import random
import sys
import time

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import aurioun_encoder as E  # noqa: E402


def retrieval(emb_a, emb_b):
    a = emb_a / np.linalg.norm(emb_a, axis=1, keepdims=True)
    b = emb_b / np.linalg.norm(emb_b, axis=1, keepdims=True)
    sim = a @ b.T
    acc = float(np.mean(sim.argmax(1) == np.arange(len(a))))
    matched = float(np.mean(np.diag(sim)))
    off = float((sim.sum() - np.trace(sim)) / (sim.size - len(a)))
    return acc, matched, off


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--triples", default=os.path.join(os.path.dirname(__file__), "crosslingual_triples.jsonl"))
    ap.add_argument("--sizes", default="8000,15000,25000,40000,0")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    import torch

    torch.set_num_threads(max(1, os.cpu_count() // 2))
    tok = E.Tokenizer.from_tokenizer_json(os.path.join(args.model, "tokenizer.json"))
    w = E.strip_prefix(E.load_safetensors(os.path.join(args.model, "model.safetensors")))
    full = E.build_torch_encoder(w).eval()

    rng = random.Random(0)
    corpus = [json.loads(l)["text"] for l in open(args.corpus, encoding="utf-8")]
    rng.shuffle(corpus)
    corpus = corpus[:500]
    triples = [json.loads(l) for l in open(args.triples, encoding="utf-8")]
    tri = {k: [t[k] for t in triples] for k in ("ar", "fr", "en")}

    t0 = time.perf_counter()
    ref = E.embed(full, tok, corpus)
    full_ms = (time.perf_counter() - t0) * 1000 / len(corpus)
    ref_tri = {k: E.embed(full, tok, v) for k, v in tri.items()}

    def tri_scores(embs):
        return {f"{a}->{b}": retrieval(embs[a], embs[b])[0] for a, b in (("ar", "fr"), ("ar", "en"), ("fr", "en"), ("fr", "ar"), ("en", "ar"))}

    allowed_total = len(E.prune_vocab(tok, 10**9))
    report = {"full_vocab": len(tok.pieces), "allowed_pieces_ar_fr_en": allowed_total,
              "full": {"crosslingual_top1": tri_scores(ref_tri), "ms_per_sentence_torch": round(full_ms, 2),
                       "tokens_per_sentence": float(np.mean([len(tok.encode(t)) for t in corpus])),
                       "match_vs_unrelated_cosine_ar_fr": retrieval(ref_tri["ar"], ref_tri["fr"])[1:]}}
    transformer_params = sum(v.size for k, v in w.items() if not k.startswith("embeddings.word_embeddings"))
    hidden = w["embeddings.word_embeddings.weight"].shape[1]
    for size in [int(s) for s in args.sizes.split(",")]:
        keep = E.prune_vocab(tok, size if size > 0 else 10**9)
        ptok = E.pruned_tokenizer(tok, keep)
        pw = dict(w)
        pw["embeddings.word_embeddings.weight"] = w["embeddings.word_embeddings.weight"][keep]
        enc = E.build_torch_encoder(pw).eval()
        got = E.embed(enc, ptok, corpus)
        cos = np.sum(got * ref, 1) / (np.linalg.norm(got, axis=1) * np.linalg.norm(ref, axis=1))
        gt = {k: E.embed(enc, ptok, v) for k, v in tri.items()}
        params = transformer_params + len(keep) * hidden
        report[f"keep_{size or 'all_allowed'}"] = {
            "vocab": len(keep),
            "params_million": round(params / 1e6, 1),
            "f32_mb": round(params * 4 / 2**20, 1),
            "cosine_to_full": {"mean": round(float(cos.mean()), 4), "p01": round(float(np.percentile(cos, 1)), 4), "min": round(float(cos.min()), 4)},
            "crosslingual_top1": tri_scores(gt),
            "tokens_per_sentence": float(np.mean([len(ptok.encode(t)) for t in corpus])),
        }
        print(size, json.dumps(report[f"keep_{size or 'all_allowed'}"], ensure_ascii=False), flush=True)
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    json.dump(report, open(args.out, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print(json.dumps({k: v for k, v in report.items() if not k.startswith("keep_")}, ensure_ascii=False))


if __name__ == "__main__":
    main()
