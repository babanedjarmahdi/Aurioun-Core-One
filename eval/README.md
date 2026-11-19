# Evaluation

One command scores the whole system on fixed sets, so every change (a new encoder, a new
rule, a retrained model) is compared on the same ground:

```bash
python eval/run.py --label <name>
```

The harness starts its own Core on a free port with a **throw-away data directory**
(nothing is written to the real memory store), runs every suite, writes
`eval/results/<name>.json` and prints a summary. Standard library only. Options:
`--suites retrieval,quantities`, `--encoder <component id>` (which component answers
`text.embed`), `--exe <path to aurioun.exe>`. The language-model fallback is off during
evaluation so the intent suites measure understanding, not generation.

## Sets

| File | Size | What it measures |
| --- | --- | --- |
| `sets/retrieval_corpus.jsonl` | 36 texts (22 listings, 14 agency notes) | the searchable corpus; Darija, MSA, French |
| `sets/retrieval_queries.jsonl` | 36 queries (13 Darija, 6 MSA, 13 French, 4 English; 27 cross-language) | `text.embed` alone, with no intent head: Recall@1/5/10, MRR, nDCG@10 |
| `sets/quantities.jsonl` | 40 order messages | quantity read by the rules, and by the language model as second reader |
| `sets/order_lists.jsonl` | 8 lists, 25 orders | stock read from the instructions, quantity and status of every order |
| `training/intent_test*.jsonl` | 129 sentences | the whole understanding layer (existing sets) |
| `training/routing_test.jsonl` | 22 sentences | which capability a request is routed to (existing set) |

The corpus holds deliberate near-misses: the same flat for sale and for rent (d03 / d32),
the same plot size in two wilayas (d05 / d33), two Oran F3 rentals (d03 / d34).

**Limits.** All new sentences were written by Claude following Algerian Darija usage
(زوج، ربعة، بغيت، نحوس، حانوت…), not collected from customers. They need a review by a
native speaker, and real (anonymised) messages should be added over time. The sets are
small: a difference of one or two items is noise. Once a set has been used to tune
something, it is no longer blind; add fresh items before claiming a gain.

## Baseline, 2026-11-19

`eval/results/baseline-2026-11-19.json`: i5-12400F, text-encoder 1.1.0, listing-rules
2.1.x, llm-local 1.0.0 with granite-3.1-1b-a400m.

| Suite | Result |
| --- | --- |
| Retrieval, all 36 | Recall@1 0.333 · Recall@5 0.764 · Recall@10 0.847 · MRR 0.510 · nDCG@10 0.579 |
| Retrieval by query language (R@1 / MRR) | Darija 0.154 / 0.374 · French 0.231 / 0.468 · MSA 0.667 / 0.711 · English 0.750 / 0.786 |
| Retrieval speed | 19.7 ms per document, 5.9 ms per query (batches of 32) |
| Intents | handwritten 0.875 · frozen 0.925 · questions 0.848 |
| Routing | 0.955 (21/22) |
| Quantities, rules | 0.825 (33/40); Darija 15/21, MSA 6/7, French 6/6, English 4/4 |
| Quantities, language model | 0.675 (27/40) |
| Order lists | 4/8 exact; 15/25 orders correct |

### What the baseline shows

- **Darija queries are the weak spot of retrieval**: Recall@1 0.15 against 0.67 for MSA.
  This is the number an encoder replacement (e.g. multilingual-e5-small) must move.
- **Quantity rules miss Darija numbers**: ربعة (4), ثمنية (8), طناش (12), خمسطاش (15),
  tens such as عشرين (20), and ربع before a noun (4). "طلبية: 3" is wrongly taken for an
  order marker.
- **Order lists fail on the stock sentence, not on the arithmetic**: "في الستوك", "بقاو",
  "المتوفر" are not recognised as stock words, and the feminine dual "علبتين" is read as 1.
- **The 1B language model is a weak second reader** (0.675), below the rules.
- **Intent regressions from the new instruction rule**: "اقترح علي وصفة حلويات للعيد" and
  "Explain quantum physics in simple words" are labelled `out_of_scope` in the sets but are
  now routed to the language model as `instruct`. With a language model installed this is
  the intended behaviour; the labels predate it. Decide whether to relabel them.
- The other intent errors predate this work (meaning routing and the intent model).

## After the Darija quantity and stock fixes, 2026-11-19

`eval/results/darija-gaps-2026-11-19.json`. Added: Darija ربعة / ربع (a quarter before
كيلو، لتر، ساعة…), ثمنية, the teens حداش…تسعطاش, the tens عشرين…خمسين, ميا, dozen /
douzaine; the feminine dual (علبتين، قارورتين); stock phrases الستوك، بقاو، المتوفر،
available, dispo; and "طلبية:" followed by a number is no longer an order marker.

| Suite | Baseline | Now |
| --- | --- | --- |
| Quantities, rules | 0.825 (33/40) | **1.000 (40/40)** |
| Order lists | 4/8 exact, 15/25 orders | **8/8 exact, 25/25 orders** |
| Quantities, language model | 0.675 | 0.700 (not changed by this work; run-to-run noise) |
| Intents, routing, retrieval | as above | unchanged |

**These two sets are no longer blind**: the rules were fixed against their errors, so
40/40 shows the listed gaps are closed, not that the rules generalise. Fresh order
messages, ideally written by someone else, are needed to measure that.
