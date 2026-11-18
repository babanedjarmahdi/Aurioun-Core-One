"""Aurioun text encoder: reference implementation used for pruning, training and export.

Everything the native (Rust) encoder does is defined here first, in plain Python + torch,
with no `transformers`/`tokenizers` dependency:

  - safetensors reader
  - SentencePiece "Precompiled" normaliser (the charsmap shipped in tokenizer.json)
  - WhitespaceSplit + Metaspace pre-tokeniser
  - Unigram (Viterbi) tokeniser
  - BERT (post-LayerNorm) forward pass + mean pooling

The Rust Expert is tested against outputs produced by this module.
"""

from __future__ import annotations

import base64
import json
import math
import struct
import unicodedata
from dataclasses import dataclass

import numpy as np

# ------------------------------------------------------------------ safetensors

_DTYPES = {"F32": np.float32, "F16": np.float16, "I64": np.int64}


def load_safetensors(path: str) -> dict[str, np.ndarray]:
    with open(path, "rb") as f:
        (n,) = struct.unpack("<Q", f.read(8))
        header = json.loads(f.read(n))
        base = 8 + n
        out = {}
        for name, meta in header.items():
            if name == "__metadata__":
                continue
            start, end = meta["data_offsets"]
            f.seek(base + start)
            arr = np.frombuffer(f.read(end - start), dtype=_DTYPES[meta["dtype"]]).reshape(meta["shape"])
            out[name] = arr.astype(np.float32) if arr.dtype == np.float16 else arr
        return out


# ------------------------------------------------------------------ precompiled normaliser


class PrecompiledCharsmap:
    """SentencePiece precompiled normaliser: a darts-clone double-array trie mapping UTF-8
    sequences to replacement strings. Applied per character (multi-character grapheme
    clusters are not merged first; see docs)."""

    def __init__(self, blob: bytes):
        (trie_size,) = struct.unpack_from("<I", blob, 0)
        self.trie = np.frombuffer(blob, dtype="<u4", count=trie_size // 4, offset=4).astype(np.uint64)
        self.normalized = blob[4 + trie_size:]
        self.cache: dict[str, str | None] = {}

    @staticmethod
    def _offset(u):
        return int((u >> 10) << ((u & (1 << 9)) >> 6))

    def _lookup(self, key: bytes):
        a = self.trie
        pos = 0
        unit = a[pos]
        pos ^= self._offset(unit)
        result = None
        for c in key:
            if c == 0:
                break
            pos ^= c
            unit = a[pos]
            if int(unit & ((1 << 31) | 0xFF)) != c:
                return result
            pos ^= self._offset(unit)
            if (unit >> 8) & 1:
                v = int(a[pos] & ((1 << 31) - 1))
                if result is None:
                    result = v  # first (shortest) match, as sentencepiece/tokenizers do
        return result

    def transform(self, ch: str) -> str | None:
        if ch in self.cache:
            return self.cache[ch]
        idx = self._lookup(ch.encode("utf-8"))
        out = None
        if idx is not None:
            end = self.normalized.index(b"\x00", idx)
            out = self.normalized[idx:end].decode("utf-8")
        self.cache[ch] = out
        return out

    def normalize(self, text: str) -> str:
        parts = []
        for ch in text:
            t = self.transform(ch)
            parts.append(ch if t is None else t)
        return "".join(parts)


# ------------------------------------------------------------------ tokenizer

SPACE = "▁"


@dataclass
class Tokenizer:
    pieces: list[str]
    scores: list[float]
    charsmap: PrecompiledCharsmap
    unk_id: int = 3
    bos_id: int = 0
    eos_id: int = 2
    pad_id: int = 1

    def __post_init__(self):
        self.index = {p: i for i, p in enumerate(self.pieces)}
        self.max_len = max(len(p) for p in self.pieces)
        self.unk_score = min(self.scores) - 10.0

    @classmethod
    def from_tokenizer_json(cls, path: str) -> "Tokenizer":
        t = json.load(open(path, encoding="utf-8"))
        assert t["model"]["type"] == "Unigram"
        blob = base64.b64decode(t["normalizer"]["precompiled_charsmap"])
        vocab = t["model"]["vocab"]
        return cls([p for p, _ in vocab], [float(s) for _, s in vocab], PrecompiledCharsmap(blob), t["model"]["unk_id"])

    def words(self, text: str) -> list[str]:
        norm = self.charsmap.normalize(text)
        return [SPACE + w for w in norm.split()]  # WhitespaceSplit + Metaspace(add_prefix_space)

    def encode_word(self, w: str) -> list[int]:
        n = len(w)
        best = [-math.inf] * (n + 1)
        back = [(0, -1)] * (n + 1)
        best[0] = 0.0
        for i in range(n):
            if best[i] == -math.inf:
                continue
            hit_single = False
            for j in range(i + 1, min(n, i + self.max_len) + 1):
                pid = self.index.get(w[i:j])
                if pid is None or pid in (self.bos_id, self.eos_id, self.pad_id, self.unk_id):
                    continue
                if j == i + 1:
                    hit_single = True
                s = best[i] + self.scores[pid]
                if s > best[j]:
                    best[j], back[j] = s, (i, pid)
            if not hit_single:  # unknown character: an <unk> step so the lattice stays connected
                s = best[i] + self.unk_score
                if s > best[i + 1]:
                    best[i + 1], back[i + 1] = s, (i, self.unk_id)
        ids, j = [], n
        while j > 0:
            i, pid = back[j]
            ids.append(pid)
            j = i
        ids.reverse()
        fused = []  # consecutive <unk> are fused into one (tokenizers' fuse_unk)
        for pid in ids:
            if pid == self.unk_id and fused and fused[-1] == self.unk_id:
                continue
            fused.append(pid)
        return fused

    def encode(self, text: str, max_tokens: int = 128) -> list[int]:
        ids = []
        for w in self.words(text):
            ids.extend(self.encode_word(w))
        return [self.bos_id] + ids[: max_tokens - 2] + [self.eos_id]


# ------------------------------------------------------------------ language pruning

FRENCH = set("àâäçéèêëîïôöùûüÿœæÀÂÄÇÉÈÊËÎÏÔÖÙÛÜŸŒÆ")
EXTRA = set("²³°€£$%‰«»“”‘’–—…·×÷")


def allowed_char(c: str) -> bool:
    o = ord(c)
    if c == SPACE or c in FRENCH or c in EXTRA:
        return True
    if 0x20 <= o <= 0x7E:  # ASCII: English, French without accents, digits, punctuation
        return True
    if 0x0600 <= o <= 0x06FF or 0x0750 <= o <= 0x077F:  # Arabic, Arabic supplement
        return True
    return False


def prune_vocab(tok: Tokenizer, keep_top: int) -> list[int]:
    """Old ids to keep: special tokens, every allowed single character, and the `keep_top`
    highest-scoring pieces made only of Arabic / French / English characters."""
    specials = {tok.bos_id, tok.pad_id, tok.eos_id, tok.unk_id}
    allowed = [i for i, p in enumerate(tok.pieces) if i not in specials and all(allowed_char(c) for c in p)]
    singles = {i for i in allowed if len(tok.pieces[i].lstrip(SPACE)) <= 1}
    ranked = sorted((i for i in allowed if i not in singles), key=lambda i: -tok.scores[i])[:keep_top]
    return sorted(specials | singles | set(ranked))


def pruned_tokenizer(tok: Tokenizer, keep: list[int]) -> Tokenizer:
    t = Tokenizer([tok.pieces[i] for i in keep], [tok.scores[i] for i in keep], tok.charsmap)
    t.unk_id, t.bos_id, t.eos_id, t.pad_id = (keep.index(x) for x in (tok.unk_id, tok.bos_id, tok.eos_id, tok.pad_id))
    t.unk_score = tok.unk_score
    return t


# ------------------------------------------------------------------ BERT forward (torch)


def build_torch_encoder(weights: dict[str, np.ndarray], n_layers: int = 12, heads: int = 12, eps: float = 1e-12):
    import torch
    import torch.nn as nn
    import torch.nn.functional as F

    def P(name):
        return nn.Parameter(torch.from_numpy(np.ascontiguousarray(weights[name])))

    class Layer(nn.Module):
        def __init__(self, i):
            super().__init__()
            pre = f"encoder.layer.{i}."
            for short, name in [("qw", "attention.self.query.weight"), ("qb", "attention.self.query.bias"),
                                ("kw", "attention.self.key.weight"), ("kb", "attention.self.key.bias"),
                                ("vw", "attention.self.value.weight"), ("vb", "attention.self.value.bias"),
                                ("ow", "attention.output.dense.weight"), ("ob", "attention.output.dense.bias"),
                                ("l1w", "attention.output.LayerNorm.weight"), ("l1b", "attention.output.LayerNorm.bias"),
                                ("iw", "intermediate.dense.weight"), ("ib", "intermediate.dense.bias"),
                                ("fw", "output.dense.weight"), ("fb", "output.dense.bias"),
                                ("l2w", "output.LayerNorm.weight"), ("l2b", "output.LayerNorm.bias")]:
                setattr(self, short, P(pre + name))

        def forward(self, x, mask):  # x [B,T,H], mask [B,T] (1 = token)
            B, T, H = x.shape
            d = H // heads
            q = F.linear(x, self.qw, self.qb).view(B, T, heads, d).transpose(1, 2)
            k = F.linear(x, self.kw, self.kb).view(B, T, heads, d).transpose(1, 2)
            v = F.linear(x, self.vw, self.vb).view(B, T, heads, d).transpose(1, 2)
            s = (q @ k.transpose(-1, -2)) / math.sqrt(d)
            s = s.masked_fill(mask[:, None, None, :] == 0, float("-inf"))
            ctx = (s.softmax(-1) @ v).transpose(1, 2).reshape(B, T, H)
            x = F.layer_norm(x + F.linear(ctx, self.ow, self.ob), (H,), self.l1w, self.l1b, eps)
            h = F.gelu(F.linear(x, self.iw, self.ib))
            return F.layer_norm(x + F.linear(h, self.fw, self.fb), (H,), self.l2w, self.l2b, eps)

    class Encoder(nn.Module):
        def __init__(self):
            super().__init__()
            self.word = P("embeddings.word_embeddings.weight")
            self.pos = P("embeddings.position_embeddings.weight")
            self.typ = P("embeddings.token_type_embeddings.weight")
            self.lnw = P("embeddings.LayerNorm.weight")
            self.lnb = P("embeddings.LayerNorm.bias")
            self.layers = nn.ModuleList(Layer(i) for i in range(n_layers))

        def forward(self, ids, mask):
            T = ids.shape[1]
            x = self.word[ids] + self.pos[:T][None] + self.typ[0][None, None]
            x = F.layer_norm(x, (x.shape[-1],), self.lnw, self.lnb, eps)
            for layer in self.layers:
                x = layer(x, mask)
            m = mask.unsqueeze(-1).to(x.dtype)
            return (x * m).sum(1) / m.sum(1).clamp(min=1e-9)  # mean pooling (sentence-transformers)

    return Encoder()


def strip_prefix(weights: dict[str, np.ndarray]) -> dict[str, np.ndarray]:
    for pre in ("bert.", "0.auto_model.", "model."):
        if all(k.startswith(pre) for k in weights if k.startswith(pre + "embeddings") or k.startswith(pre + "encoder")) and any(k.startswith(pre) for k in weights):
            return {k[len(pre):]: v for k, v in weights.items() if k.startswith(pre)}
    return weights


def embed(encoder, tok: Tokenizer, texts, batch: int = 32, max_tokens: int = 128):
    import torch

    out = []
    with torch.no_grad():
        for i in range(0, len(texts), batch):
            seqs = [tok.encode(t, max_tokens) for t in texts[i : i + batch]]
            T = max(len(s) for s in seqs)
            ids = torch.full((len(seqs), T), tok.pad_id, dtype=torch.long)
            mask = torch.zeros((len(seqs), T), dtype=torch.long)
            for j, s in enumerate(seqs):
                ids[j, : len(s)] = torch.tensor(s)
                mask[j, : len(s)] = 1
            out.append(encoder(ids, mask))
    return torch.cat(out).numpy()
