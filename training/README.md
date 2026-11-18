# Training side

Exporters that turn models from training environments into Expert packages. See docs/TRAINING_AND_DEPLOYMENT.md.

## Intent model: test sets and evaluation

| File | What it is |
| --- | --- |
| `intent_test_handwritten.jsonl` | dev set (56); its errors were inspected while building 1.0.0 |
| `intent_test2_frozen.jsonl` | test set (40) written before 1.0.0 was tuned; its errors were seen during the 1.1.0 change |
| `intent_test3_questions.jsonl` | questions about notes without a recall verb, plus control questions (33); written before the 1.1.0 change |

- `train_intents.py --extra-test FILE` scores further sets; every reported test score uses the exported head.
- `eval_intents_native.py FILE...` scores the installed native Expert (model only).
- `eval_intents_core.py FILE...` scores the whole Core (rules, model, question rule) through a running API; point it at a throw-away data directory, since "remember" requests save notes.
- `build_corpus.py` reads the CRM spreadsheet with openpyxl when installed, otherwise with a standard-library reader (identical output, checked 2026-11-18).
