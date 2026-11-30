# Real-estate Expert reads listings itself (LoRA v3, 2026-11-29)

`listing.read` on `real-estate` 1.3.0 answers the full agency schema from the local model and
the `terraflow-agency` adapter — no rules in the path.

## What was built

| | |
| --- | --- |
| Training data | 787 examples: 487 agency placemarks (`myplaces.kml`) + 300 hand-labelled RE-Gold records |
| Extra real data found | the CRM's 2,206 descriptions are **copies of the same placemarks**: only 31 are new text |
| Prompt | system turn + compact schema (same bytes in `training/build_agency_lora.py` and `experts-src/real-estate/src/main.rs`) |
| Training | 1 epoch, rank 16, lr 2e-4, 176 steps, RTX 5060 CUDA, 51 min, final loss 0.046 |
| Export | `convert_lora_to_gguf.py` → `models-src/terraflow-agency-v3-granite-1b-a400m.gguf` (5.3 MB) |
| Wiring | `terraflow-agency` id in `data/models/active.json`, `config/models.json`, and the TerraFlow edition copies |
| Serving | llama.cpp, 61 tok/s per listing (4.5 s for a 460-token answer) |

## Measured (80 held-out examples, through llama.cpp — the production path)

| field | accuracy |
| --- | --- |
| area_parts | 1.000 (see the gap below — it is measured on an empty set) |
| price_estimated | 1.000 |
| price_bargain | 0.975 |
| status | 0.963 |
| phone | 0.950 |
| utilities | 0.938 |
| deal | 0.925 |
| price_per_meter | 0.912 |
| price_in_million | 0.900 |
| location | 0.887 |
| **mean** | **0.859** (v2: 0.843) |
| property_type | 0.675 |
| area_m2 | 0.625 |
| deed_type | 0.412 |

## The gap this measurement hides

The training set contains **no example with an area split over several deeds** (`area_parts` 0,
`deed_type: mixed` 0) and **five** rent examples. So `area_parts 1.0` above means "always empty,
and every held-out record is also empty" — it is not evidence the Expert can read two deeds.

The agency listing that triggered this work fails on exactly those fields:

```
ارض 40م عرفي 39 مسجل فلاحي فيها الفوراج و تريسيتي طالب 14 للمتر عطاولو 12 يقبل المبادلة بارض وزيادة مال 100مليون
```

| field | expected | read |
| --- | --- | --- |
| property_type | أرض | أرض ✅ |
| status | مبادلة | مبادلة ✅ |
| top_up_million | 100 | 100 ✅ |
| area_m2 | 79 (40 + 39) | 40 ❌ |
| deed_type | mixed | acte_notarie ❌ |
| price_asking per_meter | 14000 | null ❌ |
| price_bargain per_meter | 12000 | null ❌ |
| utilities | [بئر, كهرباء] | [] ❌ |
| price_in_million | null | 100 (took the top-up) ❌ |

## What would close it

1. **More real multi-deed listings.** The pattern exists in the agency's records only a handful
   of times. 30–50 real listings with two deeds would teach it; nothing else will.
2. **More rent listings** (5 examples today); the CRM export adds none.
3. `listing.feedback` already records corrections; a second training pass on real corrections is
   the designed loop.

Until then the honest statement is: the Expert reads the schema itself, and it is weakest exactly
where the data is thinnest.

---

# v4 (2026-11-29, same day): multi-deed examples added

The gap above was closed with data, not rules: `training/gen_multideed.py` writes 140 examples of
one plot covered by two deeds (in the agency's own phrasings, including "60 شوية عرفي"), plus 60
rent examples. Labels are computed by the same functions that label the rest of the corpus.

| | v3 | v4 |
| --- | --- | --- |
| training examples | 787 | 895 |
| examples with two deeds (train / val) | 0 / 0 | 118 / 25 |
| rent examples (train / val) | 2 / 3 | 53 / 13 |
| final training loss | 0.046 | 0.031 |
| **the agency listing below** | 3 of 9 fields right | **8 of 9** |

Result on the 123-example validation set (through llama.cpp): mean 0.849; area_parts 0.846 (a real
measurement now), utilities 0.837, price_bargain 0.943, deal 0.902, phone 0.984, location 0.935.
Weakest: deed_type 0.512, area_m2 0.683, property_type 0.748. The v3 figure of 0.859 is **not**
comparable: that set contained no multi-deed record.

## The agency listing, v4

| field | expected | read |
| --- | --- | --- |
| property_type | أرض | أرض ✅ |
| status | مبادلة | مبادلة ✅ |
| area_m2 | 79 | 79 ✅ |
| deed_type | mixed | mixed ✅ |
| area_parts | 40 عرفي + 39 مسجل | 40 acte_sous_seing_prive + 39 acte_notarie ✅ |
| price_asking per_meter | 14000 | 14000 ✅ |
| price_bargain per_meter | 12000 | 12000 ✅ |
| top_up_million | 100 | 100 ✅ |
| utilities | [بئر, كهرباء] | [بئر] ❌ ("تريسيتي" not recognised) |

Remaining work: "تريسيتي" (electricity) needs examples in the training text; and `status` regressed
on one control case (rent examples pulled it toward للإيجار).

---

# v6 (2026-11-29): two epochs, balanced rent, "تريسيتي" examples

| | v4 | **v6** |
| --- | --- | --- |
| epochs | 1 | 2 |
| rent examples (train) | 53 | 20 |
| texts with "تريسيتي" | 0 | 56 |
| final loss | 0.031 | 0.055 (step 432, after 2 epochs) |

Measured on the **same 116 validation examples**, through llama.cpp:

| field | v4 | v6 |
| --- | --- | --- |
| property_type | 0.733 | **0.793** |
| status | 0.931 | **0.940** |
| deed_type | 0.500 | **0.595** |
| area_m2 | 0.672 | **0.698** |
| price_in_million | 0.888 | **0.931** |
| price_per_meter | 0.897 | **0.948** |
| location | 0.931 | 0.931 |
| phone | 0.974 | **0.983** |
| deal | 0.940 | **0.957** |
| area_parts | **0.845** | 0.836 |
| price_bargain | 0.914 | **0.957** |
| price_estimated | 0.974 | **1.000** |
| utilities | 0.828 | **0.905** |
| **mean** | 0.848 | **0.883** |

v6 is the installed adapter. What it still cannot do, tested directly:

| text | read |
| --- | --- |
| "فيها الكهرباء" | ['كهرباء'] ✅ |
| "فيها الغاز" | ['غاز'] ✅ |
| "فيها تريسيتي" | [] ❌ |
| "فيها الفوراج و تريسيتي" | [] ❌ |
| "فيها الماء" | ['ماء', 'بئر'] ❌ (invents بئر) |

`deed_type` (0.595) and `area_m2` (0.698) remain the weakest heads; `status` still answers
"للإيجار" for a plain sale with a registered deed in one control case. The Darija word
"تريسيتي" is not learnt even with 56 examples: 635 of 862 training texts have no utilities at
all, so the model reads the majority.

## Correction to earlier reports

The 0.854 printed by the v4/v5 install chains was measured with the **v3** adapter: those
scripts called `eval_listing_lora.py` without `--lora`, so the default path applied. The numbers
above were run with the adapter named explicitly.

---

# v8 (2026-11-29): utility variants built on the real listings

`training/gen_utilities.py` builds 2,500 variants from the agency's own 503 distinct listings,
inserting a utilities clause in the agency's phrasing (تريسيتي، الكهرباء، كهربا، الضو، رابور
الماء، الفوراج، الغاز) where the price words start. 1,000 of them (all 341 with "تريسيتي") go to
training; the other 1,500 stay in `utilities.jsonl.all`. Training set: 1,737 examples.

Fair comparison, **both adapters on the same 120 validation examples**, through llama.cpp:

| field | v6 | v8 |
| --- | --- | --- |
| property_type | 0.800 | **0.825** |
| status | **0.942** | 0.933 |
| deed_type | **0.592** | 0.500 |
| area_m2 | **0.708** | 0.675 |
| price_in_million | 0.933 | **0.950** |
| price_per_meter | **0.950** | 0.942 |
| location | **0.933** | 0.925 |
| phone | 0.983 | 0.983 |
| deal | 0.958 | 0.958 |
| area_parts | **0.842** | 0.817 |
| price_bargain | **0.958** | 0.942 |
| price_estimated | **1.000** | 0.983 |
| utilities | 0.883 | **0.892** |
| **mean** | **0.883** | 0.871 |

## What v8 bought and what it cost

Bought: the agency listing that started all this is now read **completely right**, including
"تريسيتي" → كهرباء; "فيها تريسيتي", "فيها كهربا" and "الفوراج و تريسيتي" all read correctly;
"فيها الماء" no longer invents بئر.

Cost: deed_type 0.592 → 0.500 ("عقد موثق"/"عقد مسجل" can come back as `non_specifie`), and
area_parts/area_m2/bargain each lose 1–3 points. Net mean −0.012. "الضو" is still not learnt.
