"""LoRA fine-tuning of the local language model on the agency data (GPU).

    python training/train_lora.py --base D:/aurioun-train/hf/granite-3.1-1b-a400m-instruct \
        --data D:/aurioun-train/data --out D:/aurioun-train/out/terraflow-agency

LoRA on the attention projections only (q, k, v, o): the MoE expert weights stay frozen,
which keeps the adapter small and convertible to GGUF for llama.cpp. Loss on the answer
tokens only. Before and after training the same validation set is scored with greedy
decoding, so the adapter's effect is measured, not assumed:
  listing  - field accuracy per key (exact; numbers within 0.5 %), JSON parse rate
  quantity - exact number
Writes the adapter, eval_base.json, eval_lora.json and train_log.json to --out.
"""

import argparse
import json
import math
import os
import random
import re
import time

import torch
from peft import LoraConfig, get_peft_model
from transformers import AutoModelForCausalLM, AutoTokenizer

FIELDS = ["property_type", "status", "deed_type", "location", "area_m2", "price_in_million", "price_per_meter", "phone"]
# Structured fields of the agency schema, scored by equality of their JSON form.
EXTRA_FIELDS = ["deal", "area_parts", "price_bargain", "price_estimated", "utilities"]


def load(path):
    return [json.loads(l) for l in open(path, encoding="utf-8") if l.strip()]


def encode(tok, ex, max_len):
    prompt = tok.apply_chat_template(ex["messages"][:-1], tokenize=False, add_generation_prompt=True)
    answer = ex["messages"][-1]["content"] + tok.eos_token
    p = tok(prompt, add_special_tokens=False)["input_ids"]
    a = tok(answer, add_special_tokens=False)["input_ids"]
    ids = (p + a)[:max_len]
    labels = ([-100] * len(p) + a)[:max_len]
    return ids, labels


def same(a, b):
    if isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool):
        return abs(a - b) <= 0.005 * max(abs(a), abs(b), 1)
    norm = lambda x: re.sub(r"\s+", " ", str(x)).strip() if x is not None else None
    return norm(a) == norm(b)


@torch.no_grad()
def evaluate(model, tok, val, label, limit=None):
    model.eval()
    rows = val if limit is None else val[:limit]
    per_field = {f: [0, 0] for f in FIELDS}
    extra = {f: [0, 0] for f in EXTRA_FIELDS}
    parsed = listings = qty_ok = qty_n = 0
    samples = []
    t0 = time.time()
    for ex in rows:
        prompt = tok.apply_chat_template(ex["messages"][:-1], tokenize=False, add_generation_prompt=True)
        inp = tok(prompt, return_tensors="pt", add_special_tokens=False).to(model.device)
        out = model.generate(**inp, max_new_tokens=420 if ex["task"] == "listing" else 8, do_sample=False, pad_token_id=tok.eos_token_id)
        text = tok.decode(out[0, inp["input_ids"].shape[1]:], skip_special_tokens=True).strip()
        gold = ex["messages"][-1]["content"]
        if ex["task"] == "quantity":
            qty_n += 1
            m = re.search(r"\d+", text)
            ok = m is not None and m.group(0) == gold
            qty_ok += ok
            if not ok and len(samples) < 15:
                samples.append({"task": "quantity", "prompt": ex["messages"][0]["content"][18:120], "gold": gold, "got": text})
            continue
        listings += 1
        g = json.loads(gold)
        try:
            j = json.loads(text[text.index("{"): text.rindex("}") + 1])
            parsed += 1
        except Exception:
            j = {}
            if len(samples) < 15:
                samples.append({"task": "listing", "unparsable": text[:200]})
        for f in FIELDS:
            per_field[f][1] += 1
            per_field[f][0] += same(j.get(f), g.get(f))
        for f in EXTRA_FIELDS:
            extra[f][1] += 1
            extra[f][0] += same(json.dumps(j.get(f), sort_keys=True, ensure_ascii=False),
                                json.dumps(g.get(f), sort_keys=True, ensure_ascii=False))
    res = {"label": label, "n": len(rows), "seconds": round(time.time() - t0, 1),
           "listing_json_parse_rate": round(parsed / max(listings, 1), 3),
           "listing_field_accuracy": {f: round(c / max(n, 1), 3) for f, (c, n) in per_field.items()},
           "listing_extra_field_accuracy": {f: round(c / max(n, 1), 3) for f, (c, n) in extra.items()},
           "listing_mean_field_accuracy": round(sum(c for c, _ in per_field.values()) / max(sum(n for _, n in per_field.values()), 1), 3),
           "quantity_accuracy": round(qty_ok / max(qty_n, 1), 3), "quantity_n": qty_n, "error_samples": samples}
    model.train()
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", required=True)
    ap.add_argument("--data", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--epochs", type=float, default=2.0)
    ap.add_argument("--lr", type=float, default=2e-4)
    ap.add_argument("--rank", type=int, default=16)
    ap.add_argument("--batch", type=int, default=8)
    ap.add_argument("--micro", type=int, default=4)
    ap.add_argument("--max-len", type=int, default=768)
    ap.add_argument("--skip-base-eval", action="store_true")
    ap.add_argument("--eval-limit", type=int, default=0,
                    help="score only the first N validation examples (0 = all). Generation on a 1B "
                         "MoE is ~2 tok/s under transformers, so score the full set with llama.cpp "
                         "after exporting the adapter instead.")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    torch.manual_seed(0)
    random.seed(0)
    tok = AutoTokenizer.from_pretrained(a.base)
    model = AutoModelForCausalLM.from_pretrained(a.base, torch_dtype=torch.bfloat16).to("cuda")
    train = load(os.path.join(a.data, "train.jsonl"))
    val = load(os.path.join(a.data, "val.jsonl"))
    print(f"train {len(train)}  val {len(val)}  device {torch.cuda.get_device_name(0)}", flush=True)
    if not a.skip_base_eval:
        base = evaluate(model, tok, val, "base", limit=a.eval_limit or None)
        json.dump(base, open(os.path.join(a.out, "eval_base.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
        print("base:", {k: base[k] for k in ("listing_json_parse_rate", "listing_mean_field_accuracy", "quantity_accuracy")}, flush=True)
    cfg = LoraConfig(r=a.rank, lora_alpha=2 * a.rank, lora_dropout=0.05, target_modules=["q_proj", "k_proj", "v_proj", "o_proj"], task_type="CAUSAL_LM")
    model = get_peft_model(model, cfg)
    model.print_trainable_parameters()
    enc = [encode(tok, ex, a.max_len) for ex in train]
    steps_per_epoch = math.ceil(len(enc) / a.batch)
    total = int(steps_per_epoch * a.epochs)
    opt = torch.optim.AdamW([p for p in model.parameters() if p.requires_grad], lr=a.lr, weight_decay=0.0)
    sched = torch.optim.lr_scheduler.LambdaLR(opt, lambda s: min(1.0, (s + 1) / 30) * max(0.05, 0.5 * (1 + math.cos(math.pi * s / total))))
    model.train()
    log, order, step, t0 = [], [], 0, time.time()
    while step < total:
        if not order:
            order = list(range(len(enc)))
            random.shuffle(order)
        batch = [enc[order.pop()] for _ in range(min(a.batch, len(order)))]
        opt.zero_grad(set_to_none=True)
        loss_sum, tokens = 0.0, sum(sum(1 for l in b[1] if l != -100) for b in batch)
        for i in range(0, len(batch), a.micro):
            mb = batch[i:i + a.micro]
            L = max(len(x[0]) for x in mb)
            ids = torch.tensor([x[0] + [tok.eos_token_id] * (L - len(x[0])) for x in mb], device="cuda")
            lab = torch.tensor([x[1] + [-100] * (L - len(x[1])) for x in mb], device="cuda")
            att = torch.tensor([[1] * len(x[0]) + [0] * (L - len(x[0])) for x in mb], device="cuda")
            logits = model(input_ids=ids, attention_mask=att).logits[:, :-1].float()
            loss = torch.nn.functional.cross_entropy(logits.reshape(-1, logits.size(-1)), lab[:, 1:].reshape(-1), ignore_index=-100, reduction="sum") / max(tokens, 1)
            loss.backward()
            loss_sum += loss.item()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        opt.step()
        sched.step()
        step += 1
        if step % 20 == 0 or step == total:
            log.append({"step": step, "loss": round(loss_sum, 4), "lr": sched.get_last_lr()[0], "elapsed_s": round(time.time() - t0)})
            print(log[-1], flush=True)
    model.save_pretrained(a.out)
    tok.save_pretrained(a.out)
    json.dump({"args": vars(a), "steps": total, "log": log, "train_seconds": round(time.time() - t0)}, open(os.path.join(a.out, "train_log.json"), "w"), indent=1)
    res = evaluate(model, tok, val, "lora", limit=a.eval_limit or None)
    json.dump(res, open(os.path.join(a.out, "eval_lora.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print("lora:", {k: res[k] for k in ("listing_json_parse_rate", "listing_mean_field_accuracy", "quantity_accuracy")}, flush=True)
    print("fields:", res["listing_field_accuracy"], flush=True)


if __name__ == "__main__":
    main()
