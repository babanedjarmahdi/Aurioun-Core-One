# Local language models

Aurioun Core One can run one local language model as an ordinary component
(`experts/llm-local`, kind `language-model`). It is optional: with no model, every
request the Core does not understand is still answered `abstained`, as before.

Three pieces, each replaceable on its own:

| Piece | Where | Changes when |
| --- | --- | --- |
| Model catalog | `config/models.json` | you add, remove or update a model (including your own fine-tuned one) |
| Choice of model | `language_model` in `config/aurioun.json` | you pin a model, or leave `auto` and let the Core decide per machine |
| Runner | `experts/llm-local/<version>` + llama.cpp server | the runtime itself changes; never needed to swap the model |

## How the model is chosen (`"model": "auto"`)

On every start, and on `aurioun models ...`, the Core measures the machine (physical RAM,
CPU features from CPUID, cores, free disk on the models folder) and assesses every
catalog model:

1. **RAM**: the model's `ram_mb` (weights + KV cache at its context + runtime) must be
   at most `language_model.max_ram_mb`, or half of physical RAM when that is 0.
2. **Speed**: estimated tokens/s must reach `min_tokens_per_s` (default 3). The estimate
   is per *active* parameter, so a Mixture-of-Experts model with 0.4 B active weights is
   ranked as fast as a 0.4 B dense model even though it holds 1.3 B. Constants: 12 tokens/s
   per active billion on AVX2+FMA, 2 on AVX-only (2nd/3rd-gen Core), 1.2 on SSE only,
   scaled by physical cores (2 cores = 1x, 4+ = 2x). It ranks; it is not a benchmark.
3. **Languages**: the model must support every code in `languages` (default ar, fr, en).
4. **Disk**: a model not yet downloaded must fit in the free space.

Among the models that pass, the Core prefers MoE (`prefer_moe`), then the higher
`quality`, then the faster one.

`aurioun models` prints all of this: each model's RAM, size, estimated speed, problems,
whether it is installed, what `auto` recommends, what is configured and what is active.

What `auto` picks with the shipped catalog (by the rules above, not measured on the
target laptops yet):

| Machine | Choice |
| --- | --- |
| Development machine (i5-12400F, 16 GB, AVX2) | `granite-4.0-h-tiny` (7 B total / 1 B active) |
| Machine A (i5 6th gen, 8 GB, AVX2, 4 cores) | `granite-3.1-3b-a800m` (4 GB allowance excludes the 4.5 GB models) |
| Machine B (i3 2nd gen, 4 GB, AVX only, 2 cores) | `granite-3.1-1b-a400m` (the only model estimated at >= 3 tokens/s) |

## Commands

```bash
aurioun models
```

```bash
aurioun models pull
```

`pull` with no id downloads what `auto` recommends; `pull <id>` downloads a specific
model. Both also download the llama.cpp runtime the first time. Every file is checked
against the catalog's size and SHA-256 before it is used; a mismatch deletes the file.
An interrupted download resumes when the command is run again.

```bash
aurioun models use granite-3.1-1b-a400m
```

`use <id>` pins a model, `use auto` returns the decision to the Core, `use none` turns
the language model off. It writes `language_model.model` into `config/aurioun.json`
(creating it if needed) and stops a running `llm-local` so the next call loads the new
model. If the chosen model is not downloaded yet, the previously active model stays in
use and `aurioun models` shows the choice as `pending`.

```bash
aurioun models remove olmoe-1b-7b
```

The management API offers the same: `GET /v1/language-models`,
`POST /v1/language-models/use {"model": "..."}`,
`POST /v1/language-models/pull {"model": "auto"}`, `DELETE /v1/language-models/<id>`.

## Using the model

- **Fallback**: with `language_model.fallback` on (default), a request nothing else
  understands goes to `text.generate`. The answer comes back with `"verified": false`
  and a note that no Expert checked it; the chat endpoint says so under the text.
- **Directly**:

```bash
aurioun invoke text.generate "{\"prompt\": \"اكتب رد قصير لزبون يسأل على شقة F3\"}"
```

Input: `prompt` or `messages` (chat), optional `system`, `max_tokens` (default 256),
`temperature` (default 0.3), `adapter`. Output: `text`, `model`, `finish_reason`,
`tokens`, `tokens_per_s`.

## Memory and isolation

- `llm-local` starts the llama.cpp server as its child, inside its Job Object: stopping,
  crashing or timing out the component kills the model too.
- The model does not count against `memory_budget_mb` (that budget is for the small
  Experts). Its size was bounded when it was chosen; before it starts, idle Experts are
  stopped until `min_free_ram_mb` + the model's `ram_mb` is free.
- The hard memory ceiling of the component is `hard_memory_factor` x the model's `ram_mb`.
- Unused for `idle_unload_s` (600 s), the model is unloaded.

## Adding your own model (fine-tuned, LoRA, another MoE)

Add an entry to `config/models.json`. For a file you produced yourself, give `file.path`
(absolute or relative to the project root) instead of `url`/`sha256`; it is used where it
is and never downloaded.

```json
{
  "id": "granite-dz-v1",
  "name": "Granite 3.1 1B-A400M fine-tuned on our listings",
  "moe": true, "params_total_b": 1.3, "params_active_b": 0.4,
  "languages": ["ar", "fr", "en"], "quality": 5, "context": 4096, "ram_mb": 1100,
  "file": {"name": "granite-dz-v1-Q4_K_M.gguf", "path": "models-src/granite-dz-v1-Q4_K_M.gguf"},
  "adapters": [
    {"id": "darija-replies", "description": "customer replies in Darija",
     "file": {"name": "darija-replies.gguf", "path": "models-src/darija-replies.gguf"}}
  ]
}
```

Adapters are loaded once with the model and applied per request
(`{"adapter": "darija-replies", ...}`); a request without `adapter` uses the base model.

Training path for the shipped models (all Apache-2.0): fine-tune the Hugging Face base
named in each entry's `training` field (transformers + PEFT LoRA, or full fine-tune),
then convert with llama.cpp's `convert_hf_to_gguf.py` (whole model) or
`convert_lora_to_gguf.py` (adapter) and quantise with `llama-quantize`. OLMoE is the
fully open one (weights, data and training code), so it is the one to use when the MoE
itself (router, number of experts) is what you want to change.

## Shipped catalog

| id | Total / active | Experts (active) | Languages | Q4_K_M size | `ram_mb` |
| --- | --- | --- | --- | --- | --- |
| `granite-3.1-1b-a400m` | 1.3 B / 0.4 B | 32 (8) | 12 incl. ar, fr | 784 MB | 1100 |
| `granite-3.1-3b-a800m` | 3.3 B / 0.8 B | 40 (8) | 12 incl. ar, fr | 1923 MB | 2350 |
| `olmoe-1b-7b` | 6.9 B / 1.3 B | 64 (8) | en | 4018 MB | 4750 |
| `granite-4.0-h-tiny` | 7 B / 1 B | 64 (6) | 12 incl. ar, fr | 4035 MB | 4500 |

`ram_mb` figures are estimates (`"measured": false`) until measured on each machine.
Runtime: llama.cpp `b12521`:
- CPU (default): `llama-b12521-bin-win-cpu-x64.zip` (CPU build that selects its SSE/AVX/AVX2 code path at run time).
- CUDA (optional, when an NVIDIA GPU + driver is detected and `language_model.gpu` is `"auto"`, the default): `llama-b12521-bin-win-cuda-13.5-x64.zip` + `cudart-llama-bin-win-cuda-13.5-x64.zip` unpacked into the same CUDA runtime directory, launched with `-ngl 99`. Set `language_model.gpu = "off"` to force CPU. If the CUDA server exits during load, `llm-local` automatically restarts the CPU variant within the same request and marks the response `cpu-fallback`.

## Tasks and order lists

Two request forms no longer reach the listing Experts:

- **Instructions** that start with a task verb ("قم ب…", "صنف", "لخص", "ترجم", "اكتب",
  "translate", "summarize", "rédige", …) go straight to `text.generate` (answer marked
  unverified). Without a language model they are answered `abstained`.
- **Order lists**: at least two numbered orders ("الطلب 1 …", "Order 2 …",
  "Commande 3 …"). The Core reads each quantity with rules (digits, number words in
  Arabic / Darija / French / English, Arabic duals such as "هاتفين", "زوج"; a number right
  after a product name such as "iPhone 15" is a model, not a count), reads the stock from
  the instructions ("كمية … هي 3 متبقية", "stock left: 4"), and allocates it exactly, first
  come first served: `accepted`, `out_of_stock` once nothing is left, `insufficient` when an
  order is larger than what is left (a later smaller order can still be served). When a
  language model is installed it reads every quantity a second time; a different reading
  is shown per order and makes the result `uncertain`, but the written quantity is the one
  used. One product per list.

Measured on the iPhone example (stock 3, five orders): allocation correct (2 + 1 accepted,
three out of stock); `granite-3.1-1b-a400m` as second reader agreed on 3 of 5 quantities
(it read "هاتفين" as 1 and "زوج" as 10).

## Agency LoRA (`terraflow-agency`), 2026-11-19

Trained with `training/build_lora_data.py` + `training/train_lora.py` on the RTX 5060
(21 minutes, 752 steps, rank 16 on attention only, 2.75 M trainable parameters of 1.34 B):
3,007 training / 330 validation examples from the 1000 KML cases, Training data.txt, the
508 CRM rows (prices read by `real-estate`, deeds by `listing-rules`), and generated Darija
order messages. KML locations and statuses that came from coordinates / map folders, not
from the text, were removed. Converted with llama.cpp `convert_lora_to_gguf.py` (5.5 MB,
`models-src/`, git-ignored) and declared on `granite-3.1-1b-a400m` in `config/models.json`.

| | Base | LoRA |
| --- | --- | --- |
| Listing → JSON, mean field accuracy (330 held-out, by placemark) | 0.20 | **0.843** |
| per field: type / status / deed / location / area / price / price per m² / phone | 0.19 / 0.01 / 0.05 / 0.05 / 0.19 / 0.28 / 0.35 / 0.50 | 0.89 / 0.89 / 0.90 / 0.80 / **0.37** / 0.95 / 0.96 / 0.99 |
| Order quantities, independent `eval/sets/quantities.jsonl` (production path, llama.cpp) | 28/40 | **38/40** |

`area_m2` stays weak: the labels mix the plot area and the built area. The commerce
Expert uses the adapter for its second reading; listings do not use the model yet.

### The model as a third listing reader (`real-estate` / `listing.read`)

Built and measured, then **left out of automatic routing**. Agreement with the rules:

| | property type | price | phone |
| --- | --- | --- | --- |
| 120 real listings (overlap the training sources) | 45/68 | 52/55 | 16/16 |
| 22 listings never seen (eval corpus) | **12/21** | 5/6 | — |

Failures: French listings (a villa and a duplex read as land), labels outside the other
readers' set (أرض فلاحية / مزرعة, مستودع for a carcasse), "مليار ونص" read as 1000. Since
a disagreement makes the Core report a conflict and choose no value, this voter would
replace correct answers by conflicts and add ~1.1 s per listing. To make it vote, add the
listing routing (as on `listing.price`) to `listing.read` in the manifest. To make it good
enough: French listings and one label set (the listing-rules labels) in the training data.

### LoRA v2 (active), 2026-11-19

Same recipe, plus: every label mapped to the listing-rules set (type, status, deed), and
900 French / English / Arabic listings generated from the real records' fields
(`training/lora_v2.py`). 3,823 training / 414 validation examples, 36 minutes. v1 is kept
in `models-src/` for rollback.

| | v1 | v2 | rules |
| --- | --- | --- | --- |
| Validation, mean field accuracy | 0.843 | **0.933** (area 0.37 → 0.72) | — |
| Blind set `eval/sets/listings_blind.jsonl` (20, written before v2): type | 11/20 | **15/20** | 14/20 |
| Blind set: price | 14/20 | **17/20** | 20/20 |
| Unseen listings: type agrees with the rules | 12/21 | **19/21** | — |

As a fallback reader (fields used only where no other Expert answers) it changed **no**
final answer on the blind set (type 13/20, price 12/20 with or without) and cost 1.07 s
instead of 0.05 s per listing, so `listing.read` is not routed; it is callable directly.
The final price was 12/20 although the real-estate price reader got 20/20: listing-rules
read "مليار و250 مليون" as 250 and the conflict left no price. Fixed in listing-rules 2.2.0:
final price 17/20.
