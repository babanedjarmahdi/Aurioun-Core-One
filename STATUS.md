# Status (2026-11-18)

Every "verified" item below was executed on the development machine (Intel i5-12400F,
16 GB, Windows 11, no GPU used). Nothing has run on the two target laptops yet.

## Verified (built, tested, and measured)

| Component | Evidence |
| --- | --- |
| Native Core `aurioun` (Rust): registry, supervisor, scheduler, understanding, logic, planner/orchestrator, verification, memory, management API, CLI | 44 unit + 17 integration + 2 MCP tests; system benchmark |
| Learned understanding behind the rules (clear listings, 3+ routing keywords or a quantity, skip the model: on 3,429 texts 3,373 → 3,404 correct, test sets unchanged, listing p50 25.1 → 1.7 ms): the Core asks `text.intent` only when its exact rules do not decide, uses the answer at confidence >= 0.5, and records the deciding layer (`rules`, `model`, `keywords`, `none`) | unit tests; 20/20 intents on an end-to-end set in ar/fr/en (greeting, remember, recall, search, listing, calculation, out of scope); without the encoder every rule path still works and the rest abstains |
| Multi-step planner (since 2026-11-18 a new line or "then" starts a new request only when a request verb follows, so multi-line listings stay whole; before, 2,554 of 3,300 real listings were split line by line): a request asking for several things is split into steps; "save it", "price per m²" or "price * 1.1" become steps that depend on the earlier listing and use its fields; steps of one level run in parallel; a step whose source failed is skipped | 5 unit tests; end to end in ar/fr/en: listing then save then price per m² (3 steps, 2 levels), search then recall, calculation and remember, references with no listing (abstain with a reason), "و سجل عقاري" not split |
| `listing-rules` 2.1.0 (active): every Algerian wilaya and commune (official list: 58 wilayas, 1,541 communes, Arabic and French names) plus 51 neighbourhoods, matched as whole words; the most specific place wins and its wilaya is reported (`wilaya`, `location_level`); names that are also first names or everyday words need "بلدية" or their own wilaya; a named wilaya rules out places elsewhere | old vs new on labelled listings: test set wilaya 153 -> 166 of 224, commune / neighbourhood 75 -> 128 of 147; 1,000 cases wilaya 915 -> 1,000, commune / neighbourhood 449 -> 852; locked benchmark wilaya 114 -> 116 of 190 (59 texts name no place); 8 unit tests; 19/19 protocol checks; 13.8 MB loaded |
| `listing-rules` 2.0.0 (native Rust): port of the 1.1.0 JavaScript rule engine; every regular expression translated with JavaScript's ASCII `\d` / `\s` / `\b` meaning, look-aheads emulated | identical outputs on all 9 fields for 5,484 texts (105 hand-written edge cases in git, 5,379 local listing texts); 19/19 protocol checks; vs Node 1.1.0 measured the same day: loaded 12.9 vs 56.1 MB, 0.10 vs 0.25 ms per text, 45,047 vs 7,261 texts/s at batch 32, first request 1.5 vs 34 ms; load 32 vs 20 ms (pattern compilation) |
| `listing-rules` 1.1.0 (Node): prices written in French or English ("2000 millions", "3,5 milliards", "1.2 billion"); decimal commas no longer read as separators ("3,5 مليار" was 5000, now 3500); version reported from its manifest | 7 unit tests (1 new); installed and activated through the Core, 1.0.0 kept for rollback |
| Semantic memory: notes are stored with their sentence vector; recall ranks by 0.7 x meaning + 0.3 x keywords | unit tests; end to end, an English and a French question both found a note saved in Darija (no shared word) |
| Text encoder speed (2026-11-18): register-blocked matrix tiles and a thread pool (rows and attention heads split across up to 4 threads, chunks claimed dynamically) | parity with the Python reference unchanged at every kernel level; thread-count independence tested bit for bit; one sentence through the protocol 29.4 -> 9.2 ms (4 threads), 20.4 ms (1 thread); 26-token sentence in process 33.0 -> 7.3 ms |
| `text-encoder` 1.1.0 (active; 1.0.0 kept for rollback): intent head retrained with question-form recall ("did X agree…?") and matching search / out-of-scope questions; the Core sets listing and remember aside for questions (they are statements) | Whole Core, cases correct, before → after: question set (33, written before the change) 14 → 28; frozen test (40) 40 → 39; dev set (56) 52 → 51. Model alone: questions 0.42 → 0.73, frozen 0.95 → 0.95. Parity with the Python reference exact on all kernel levels. 1.0.0 was retrained from its saved corpus and is byte-identical to the original |
| `text-encoder` 1.0.0 (native Rust): multilingual MiniLM-L12 restricted to Arabic/French/English (106,240 pieces, int8 word table, 121 MB) with an 8-intent head trained on the user's three files | 19/19 protocol checks; parity with the Python reference (min cosine 1.000000, identical token ids, 0 changed intents) on SSE2, AVX, AVX2+FMA; frozen hand-written test 0.95 (ar 0.90, fr 1.0, en 1.0); loaded 140 MB, 29 ms per sentence |
| `listing-classifier` 2.1.0 (native Rust): retrained with 1,447 new records from the three files | locked benchmark: property type 0.921 (2.0.0: 0.900), status 0.963 (0.953), deed 0.740 (0.715); parity with PyTorch 4.2e-7 |
| Local language model (2026-11-18): `language_model` config (`auto` / catalog id / `none`), catalog `config/models.json` (4 MoE models, llama.cpp b12521 runtime, real SHA-256 and sizes from Hugging Face / GitHub), per-machine choice (RAM allowance, CPU class speed estimate, languages, disk), `aurioun models` / `pull` / `use` / `remove` and `/v1/language-models`, `llm-local` 1.0.0 component, fallback for unknown requests marked `verified: false` | 11 unit tests (choice on modern / 8 GB / 4 GB / AVX-only machines, pinned, none, languages, RAM cap, SHA-256 vectors); end to end here: runtime (25.6 MB) and `granite-3.1-1b-a400m` (784 MB) downloaded and SHA-256-verified by `models pull`; `text.generate` cold start 1.67 s including model load, 86 tokens/s; 1.04 GB resident with `--no-repack` (1.63 GB without, same speed); `auto` recommends `granite-4.0-h-tiny` here and runs the installed 1B-A400M as interim; `use` pin / not-downloaded pin (previous model kept) / `none` (unknown request abstains) / `auto`; `remove` of the active model refused; no `llama-server` left after the Core exits |
| `listing-rules` 2.2.0 (active; 2.1.1 kept for rollback): compound milliard prices ("مليار و250 مليون" was 250, "3 مليار و 200 مليون" was 3000, "1 milliard 300 millions" was 1000); the remainder never taken from the next line, an area, or a following word ("2 ملاير، 5 غرف") | price conflicts with the real-estate reader on 5,379 real listings 118 → 5 (the rest: one ambiguous listing, "720م كاش 700مليون"); agreed prices 2,360 → 2,554; final price on the blind set 12/20 → 17/20; evaluation suite unchanged; differs from the JavaScript 1.1.0 reference on 218 price fields, all of this kind |
| LoRA v2 (active): listing-rules labels + generated French/English/Arabic listings | validation 0.933; blind set type 15/20 (v1 11), price 17/20 (v1 14); unseen type agreement 19/21 (v1 12); as fallback reader no change to final answers, 20x slower, so not routed |
| `listing.read` (real-estate): the LoRA model as a listing reader through text.generate + json.validate; not routed by default after measurement | agreement with the rules on 22 unseen listings: type 12/21, price 5/6 (120 real listings: type 45/68, price 52/55, phone 16/16); 1.1 s per listing |
| Agency LoRA `terraflow-agency` on granite-3.1-1b-a400m (2026-11-19, `docs/LANGUAGE_MODELS.md`) | held-out listing field accuracy 0.20 → 0.843; independent quantity set through llama.cpp 28/40 → 38/40; adapter loaded by llm-local (log: 1 adapters) |
| Tools and Experts split (2026-11-19, `docs/TOOLS_AND_EXPERTS.md`): ACP calls from components to the Core (nested, no deadlock) and push events; event bus with rules; permissions (fs_read / fs_write / net / db / desktop / exec) checked before start and enforced by tools; approvals with plan, backup and audit; tools `fs`, `web`, `db`, `reason`, `desktop`, `tools`; Experts `real-estate`, `commerce`, `telegram-pc`; generic routing (`patterns`, `intents`, `exclusive`); real-estate and commerce logic removed from the Core | 68+ Core tests and tool tests; end to end: fs write → plan → approve → backup, `../` escape refused; web search (Arabic), Wikipedia (fr), fetch, 127.0.0.1 refused; db on a throw-away PostgreSQL: parameters bound, injection stays text, writes need approval; desktop screenshot (valid PNG), windows, UI elements, CPU; evaluation after the refactor identical to before (intents 0.875 / 0.925 / 0.848, routing 0.955, quantities 40/40, order lists 25/25) |
| Process isolation (Windows Job Objects): whole-tree kill, hard memory ceiling, no crash dialogs | tests: grandchild killed with its parent; 600 MB runaway stopped at 128 MB |
| Crash recovery, deadlines, circuit breaker | tests + benchmark: Expert killed externally, next request `partial`, the one after `ok` |
| Memory budget with LRU eviction, atomic admission | tests (incl. 20 rounds of simultaneous cold starts); benchmark under a 60 MB budget |
| Install / activate / rollback / remove / enable / disable (atomic file operations) | integration tests |
| Output verification against manifest schemas; reconciliation reporting agreement, conflict, uncertainty | unit + end-to-end |
| Runs without Ollama, Hermes or a GPU | tests run with no Experts at all; the Core process loads 13 system modules, none GPU, Ollama, Hermes, Python or ONNX |
| `listing-classifier` 2.0.0 (native Rust) | 19/19 protocol checks; parity with PyTorch on 433 texts (max probability difference 4.2e-7, 0 changed predictions) on the SSE2, AVX and AVX2+FMA kernels |
| `listing-classifier` 1.0.0 (Python, kept) | 19/19 protocol checks |
| `listing-rules` 1.0.0 (Node) | 19/19 protocol checks; 6 unit tests |
| MCP server (`aurioun mcp`) | 2 tests; OpenCode reports it connected; Hermes Agent 0.21.0 reported "Connected, Tools discovered: 8" (registration since lost: Hermes was reinstalled) |
| Web console (served at `/`, TerraFlow CRM design) | used in the browser: requests, Experts, memory, system pages; Arabic/English, light/dark |
| API caller checks (Host, Origin, JSON content type) | unit test + probes: own origin 200, foreign origin / host 403 |
| OpenAI-compatible chat endpoint for OpenCode | 5 unit tests; OpenCode 1.19.6 sessions: listing, calculation, memory, refusal; title requests not executed |
| Build and packaging (`build.ps1 -Package`) | zip unpacked into an unrelated folder and run from there |

## Implemented but not verified

- `benchmarks/run-on-this-machine.ps1` (the laptop procedure): not run end to end; every
  command it chains was run individually.
- Hermes using Aurioun's tools inside a conversation. Needs Hermes' model provider (paid
  or external), not run.
- Linux and macOS code paths (process isolation falls back to killing the direct child):
  compiled for Windows only.
- Execution on CPUs without AVX2: the binaries target baseline x86-64 and every
  AVX/AVX2 path sits behind a CPUID check, and the SSE2 and AVX kernels were forced and
  tested here. They have not run on such a CPU.

## Designed only (no code)

- Ollama adapter (`docs/INTEGRATIONS.md`): no model is installed in Ollama, so nothing to verify against.
- A fuller graphical management interface (the web console covers the main operations).
- Binary payloads in the protocol (needed for image, audio and video Experts).
- Packaging `terraflow-mlm` training as a reusable training backend component.

## Not done

- Measurements on Machine A (i5 6th gen HQ) and Machine B (i3 2nd gen).
- OCR, ASR, TTS, vision, video Experts. None exist; the old project's files are placeholders.

## Known limitations

- **Telegram is installed but not connected**: the `.env` files found (telegram_pc_agent,
  Aguira) have empty token and key values. Fill `data/secrets/telegram-pc.json`
  (`docs/TOOLS_AND_EXPERTS.md`, section 7). The agent loop, approvals by button and
  notifications have not run against Telegram yet.
- **No SQLite, no crates that compile C** on this machine (no C compiler; the toolchain's
  dlltool fails). HTTPS goes through Windows `curl.exe`, PostgreSQL through `psql.exe`.
- Derived steps and field words are declared by Experts (`derived`, `field_words`); the
  planner keeps only a few splitting hints ("سجل عقاري").

- **The 1B-A400M language model is weak in Arabic and Darija.** Asked "شكون ربح كأس العالم 2018؟"
  it answered with an incoherent Arabic sentence (the answer is marked unverified, but it
  is still wrong). English answers were sensible. `granite-4.0-h-tiny` (recommended on
  12 GB+ machines) and `granite-3.1-3b-a800m` were not downloaded or run here (7 GB free
  on this disk); their `ram_mb` figures are estimates. A Darija LoRA or fine-tune is the
  way to make the small model useful in Arabic (`docs/LANGUAGE_MODELS.md`).
- **The speed estimate that drives `auto` is a heuristic** (tokens/s per active billion
  per CPU class). It predicted 60 tokens/s for the 1B-A400M here; measured 86. Not checked
  on AVX-only CPUs.

- **Understanding is rules first, then a small classifier, not a language model.** The
  encoder sorts a request into one of 8 intents; it cannot answer open questions, and
  out-of-scope requests are still answered with `abstained`. Questions about notes
  without a recall verb are now mostly understood (28/33 on the question set), but not
  all: "Quand est le rendez-vous chez le notaire ?" is read as a help request and "which
  buyer needs a loan?" as a search. Teaching question-form recall made one off-topic
  question ("شكون الممثل…؟") read as recall; it then finds no note and abstains.
- **The frozen test is no longer blind for the intent model.** Its errors were looked at
  during the 1.1.0 change (one balancing round of search / out-of-scope questions was
  added afterwards, written so as not to copy test wording). The question set
  (`training/intent_test3_questions.jsonl`) was written before any change and is the
  cleaner measure; at 33 sentences it is small.
- **Places outside the official list are only known if listed by hand.** Neighbourhoods
  and local areas (اتجامن, لزون, عطروش in Ghardaïa) are not in the official division; 51 are
  known. A commune name shared by several wilayas, with no wilaya in the text, is reported
  without a wilaya. The source list (github.com/othmanus/algeria-cities) has no license file;
  it is the public administrative division.
- **The planner is rule-based.** It splits only at explicit sequencing words (then,
  puis, ثم, بعدها) or at and / et / و directly followed by a request verb, and a
  reference always points to the most recent listing or search in the same request.
  "Compare the two listings" or plans that need a language model to decompose are not
  handled. Prices are in the listing's own unit (million = مليون = 10,000 DA); an English
  "million" is read with the same convention.
- **Arabic intent accuracy is lower than French and English** (0.90 vs 1.0 on the frozen
  test of 40 sentences; 0.70 on the 56-sentence dev set before the Darija rules were
  added). The test sets are small.
- **Memory vectors are only as good as the encoder.** Cross-language similarity of a
  correct match can be as low as 0.34. Recall returns the best note by meaning when it
  scores at least 0.30, plus notes within 0.08 of it (thresholds set on 11 questions x 8
  notes). A place written in another script ("Bir El Djir" vs "بئر الجير") is not
  matched. Notes saved before an encoder was installed have no vector and are found by
  keywords only.
- **The classifier improved only modestly.** 2.1.0 gains 1-5 points on the locked
  benchmark but loses about 1 point on the in-distribution test set (property type 0.943
  vs 0.957).
- **Benchmark labels contain errors.** Six locked-benchmark / validation records written
  in French are mislabelled (e.g. "acte notarié et livret foncier" labelled
  `non_specifie`, a monthly rental labelled for sale). Deed-type scores of around 0.70 on
  the locked set are partly label error. The benchmark was not edited.
- **Requests the keywords cannot settle still cost an encoder call** (about 20 ms warm):
  questions, two-keyword statements without a quantity, and texts no keyword matches.
  Clear listings (3+ keywords or a quantity, 97% of the 2,550 keyword-routed texts
  measured) skip it: listing p50 1.7 ms.
- **The text encoder is the largest memory user** (146 MB of 210 MB with all three
  Experts loaded).
- **Warm request latency has a tail.** p50 is 1-2 ms, but p95 is 15-25 ms even for a pure
  calculation. 15.6 ms is the Windows timer tick, so the cause is probably on the HTTP
  path; not investigated.
- **No authentication on the management API.** It binds to 127.0.0.1 only and refuses requests from other websites (Host / Origin / content-type checks), but any local program can call it.
- **The Python Expert's model file is a pickle** (`vectorizer.joblib`): load only trusted
  packages. The native Expert reads JSON and raw floats only.
- **Hard memory ceiling.** It applies to committed memory (Windows Job Object), which can
  be far above the working set. The Python stack committed 827 MB until BLAS threads were
  limited to 1.

## Technical debt

- `supervisor.rs` keeps one process per component and single-flight calls. Manifests
  already declare `concurrency`, but values above 1 are not honoured yet.
- The supervisor's memory budget uses declared `loaded_mb`, not live RSS.
- The native rule Expert reproduces the JavaScript engine, quirks included (for example
  `أرض\b` only matches before an ASCII letter or digit, as in JavaScript). Changing a rule
  now means changing the Rust port; the JavaScript versions remain only for rollback and
  as the parity reference.
- The memory provider rebuilds its index from the JSONL file on first use; there is no
  compaction or deletion. Vectors are stored as JSON numbers (about 4 KB per note).
- Every request the rules do not decide costs one encoder call (about 10-30 ms warm, plus
  a cold start of about 100 ms after the idle unload).
- Model files are committed to git (classifier 1.0.0: 20 MB, 2.0.0: 17 MB). Fine for a
  private repository; a model store is preferable once there are more models.
