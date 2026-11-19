# Routing by meaning

The Core sends a request to the Expert that can answer it without holding any domain
knowledge itself. Each capability describes itself in its manifest; plugging an Expert in
extends what the Core understands, unplugging it takes that away. Nothing is retrained.

## How a capability declares itself

```json
"routing": {
  "examples": [
    "convert 5 hectares to square meters",
    "convertir 2 hectares en mètres carrés",
    "حول 3 هكتار الى متر مربع",
    "شحال 2 مليار بالدينار"
  ],
  "input_template": {"texts": ["$TEXT"]},
  "output_path": "/conversions/0"
}
```

- `examples`: requests the capability answers, in any language (Arabic, Darija, French and
  English work with the installed encoder). A few dozen varied ones are enough.
- `keywords` (optional, may be combined): word-boundary matches, used without an encoder.
  A capability with examples only is reachable by meaning only.

## What the Core does

1. When components change, the Core embeds every usable capability's examples with the
   `text.embed` Expert, once, and caches the vectors in `data/routing-index.json` (rebuilt
   when the set of examples or the encoder changes).
2. For a request the exact rules do not settle, one encoder pass (`text.intent` with
   `"with_embedding": true`) gives both the intent prediction and the request's vector.
   Each capability scores the best cosine similarity to its examples.
3. The best capability is used if it scores at least 0.55, together with any within 0.05
   of it (two Experts answering the same kind of request both get it).
4. Priority:
   - the Core's exact rules first (calculate, remember, recall, help, multi-step plans);
   - the intent model's own intents (calculate, remember, recall, help, greeting);
   - what keywords decided, or nobody understood, may be routed by meaning;
   - what the intent model decided (a listing, a property search, out of scope) is
     overridden only by a capability the model cannot know: one declared by examples
     alone. The model was trained before such capabilities existed;
   - if every capability reached by meaning declines the request (`abstain`), the Core
     answers as it had decided before routing by meaning. A capability's examples can be
     close to a request it cannot serve; the Expert knows better.
5. The result records `source: "meaning"`, the three closest capabilities with their
   scores (`understanding.meaning`), and `meaning_declined` when the fallback was used.

## Measured (2026-11-18)

New `units` Expert (area, length, Algerian money conversion), declared by examples only:

- held-out routing set (22 requests written before measuring, ar/fr/en): 20 correct.
  Conversions scored 0.62-0.94 on `units.convert`, off-topic requests at most 0.46. Misses:
  one conversion at 0.53 (below the threshold, not tuned), one intent-model error;
- intent test sets unchanged: questions 28/33, frozen 39/40, dev 51/56; all 3,429
  labelled texts 3,404 correct, as before;
- unplugging `units` (disable) sends conversion requests back to the model's decision;
  plugging it back restores them. No other change.

Without the encoder, routing falls back to keywords; capabilities with examples only are
then unreachable from free text (still callable directly).

## Writing good examples

- Cover the languages and registers users write in (MSA, Darija, French, English).
- Vary the wording; the score is the closest single example.
- Make the Expert decline what is not its job (return `"abstain": true`): the Core then
  falls back. `units` answers only when a conversion is asked for (a target unit, or a word
  such as convert / حول / كم / combien / how many), not every quantity it sees.
- Check with `training/eval_routing.py` against a running Core.
