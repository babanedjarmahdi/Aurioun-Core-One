# Tools, Experts and the Core

Aurioun Core One is a general engine. Real estate, commerce, PC control… are **domains**,
each carried by its own Experts. The Core knows no domain vocabulary, and a tool knows no
domain either.

## 1. Three kinds of parts

| | Core | Tool | Expert |
| --- | --- | --- | --- |
| What it is | orchestration: understand, plan, route, verify, permissions, events, memory | a deterministic capability any part can use | domain knowledge or a learned model |
| Examples | planner, reconciliation, event bus | `fs.read`, `fs.edit`, `web.search`, `db.query`, `datetime.resolve`, `reason.decide` | `listing.extract` (real estate), `orders.allocate` (commerce), `text.generate` (language model), `pc.*` (Telegram PC agent) |
| Has a model? | no | **never** | often (classifier, encoder, LLM) — or domain rules |
| Domain words? | **never** | **never** | yes, that is its job |
| Side effects | memory, logs | declared in its manifest (`permissions`), enforced by the Core and by the tool | only through tools |
| Manifest `kind` | — | `tool` | `expert`, `language-model` |

Rules that keep this clean:

1. An Expert that needs to read a file, fetch a page, query a database or resolve a date
   **calls a tool through the Core** (section 3); it does not reimplement it.
2. A tool is replaceable by any other component offering the same capability names with
   the same schemas. Every tool is our own source code (Rust), compiled to one small
   binary, so any tool can be changed or improved; third-party code enters only as
   compiled-in libraries.
3. The Core routes by **capability**, never by component name. Several providers of one
   capability are chosen by language, resources and configuration.

## 2. Tool families

| Component | Capabilities | Permission |
| --- | --- | --- |
| `tools` | `datetime.resolve`, `table.read`, `json.validate` | fs.read |
| `fs` | `fs.list`, `fs.read`, `fs.search` (fast regex/text search), `fs.diff` (compare files or texts), `fs.write`, `fs.edit` (exact replace), `fs.watch` (events) | fs.read, fs.write |
| `web` | `web.search` (keyless providers, pluggable), `web.fetch` (page → readable text), `knowledge.lookup` (Wikipedia / Wiktionary), `api.call` (HTTP JSON), `url.watch` (events) | net |
| `db` | `db.query` (SQLite, PostgreSQL; read-only unless granted), `db.watch` (events) | db |
| `reason` | `reason.decide` (weighted decision matrix), `reason.rules` (if/then rules over facts), `reason.compare` (field-by-field comparison of records) | none |

Language-model Experts use `json.validate` to check their structured output; any Expert
uses `datetime.resolve` for dates, and so on.

## 3. Protocol additions (ACP v1, backward compatible)

**Calls from a component to the Core.** While handling a request, a component may write

```json
{"call": 7, "capability": "fs.read", "input": {"path": "notes.txt"}}
```

and the Core answers on its stdin with `{"call": 7, "ok": true, "result": {...}}` (or an
error). The Core runs the capability like any other request: schema checks, permissions,
deadlines. A component cannot call its own capabilities (no re-entry). Depth is limited
to 3 nested calls.

**Events.** A component may write at any time

```json
{"event": {"type": "fs.changed", "source": "fs", "data": {"path": "...", "change": "modified"}}}
```

The Core appends it to `data/events.jsonl`, shows it in `GET /v1/events`, and runs the
matching **rules** from configuration:

```json
"events": {"rules": [
  {"on": {"type": "fs.changed", "match": {"path": "*.xlsx"}}, "do": {"capability": "table.read", "input": {"path": "$data.path"}}},
  {"on": {"type": "url.changed"}, "do": {"capability": "pc.notify", "input": {"text": "$data.url changed"}}}
]}
```

Components that emit events declare `"persistent": true`; the Core starts them with
`serve` and never stops them for being idle.

## 4. Permissions and approvals

Configuration (`config/aurioun.json`, key `permissions`):

```json
"permissions": {
  "fs_read":  ["E:/Docs", "data/files"],
  "fs_write": ["data/files"],
  "net": {"enabled": false, "hosts": []},
  "db":  {"enabled": false, "connections": {}},
  "exec": {"enabled": false, "commands": []},
  "approval": "required"
}
```

- A component declares what it needs in its manifest (`"permissions": ["fs.write", "net"]`).
  The Core starts it only if the configuration grants it, and passes the grant to the
  process (`AURIOUN_PERMISSIONS`, JSON); the tool enforces it again (defence in depth).
- With `"approval": "required"`, any writing action (file write/edit, non-GET request,
  database write, command) first returns a **plan** (for a file: the diff). The Core keeps
  it in `data/approvals/` and answers `needs_approval` with its id. It runs only after
  `aurioun approve <id>` (or the API, or the Telegram Expert). Every changed file is backed
  up to `data/backups/` first; every action is logged in `data/audit.jsonl`.

### PC actions the Core decides itself (`core/src/actions.rs`)

A request that starts with a creation verb and names something to create is an
**action**. Examples: "create an excel file under name test in the desktop", "أنشئ ملف
اكسل باسم test على سطح المكتب", "crée un dossier Projets dans Documents", "ديرلي ملف وورد
سميه عقد". Polite openings like "please", "من فضلك" and "svp" are allowed.

- **Understanding.** The Core reads the action deterministically, in English, French,
  Arabic and Darija:
  - what to create: an Excel, Word, text or CSV file, a file whose name carries its
    extension, or a folder;
  - its name, from "named", "under name", "باسم", "سميه", "nommé" and the like;
  - where: the Desktop, Documents, Downloads, or any path the user gives. With no place
    named, the Desktop is used, and the answer says so;
  - what to write in it: "… and write on it hello world", "containing …", "واكتب فيه …",
    "et écris dedans …". A text or CSV file gets the text. In an Excel file each line goes
    in column A, from A1 down. In a Word document each line is a paragraph.

  Writing into an existing file is understood too: "write hello in test.txt", "اكتب مرحبا
  في الملف test.txt", "ajoute … dans le fichier notes.txt". The text is added at the end
  of a text-like file, and the file must already exist. Existing Excel and Word files are
  not edited yet; the Core says so and asks nothing.

  No language model decides; the model stays an Expert for general answers.
- **Running it.** The Core writes a PowerShell script for the action and asks the `exec`
  tool's `shell.script` capability to run it.
  - `shell.script` always returns a plan first. The approval shows the purpose (for
    example "Create an Excel workbook named "test.xlsx" on the Desktop") and the whole
    script.
  - In the web console the answer has **Approve and run** and **Reject** buttons; the CLI
    uses `aurioun approve <id>`.
- **Safety rules in the script.**
  - It never overwrites: an existing name stops it, and nothing changes.
  - Excel and Word files are real, empty Office Open XML packages, written without Office
    installed.
  - Names are cleaned of the characters Windows forbids.
  - The run is in the audit log.
- **Configuration.** `permissions.exec.enabled` must be true. `permissions.exec.commands`
  is the allow-list for free `shell.run` commands only; scripts written by the Core do not
  use it, because each one waits for approval.

## 5. Domains

| Domain | Experts | Moved out of the Core |
| --- | --- | --- |
| real estate | `listing-classifier`, `listing-rules`, `real-estate` (price shorthand, property search) | property search intent, listing vocabulary in the planner, the real-estate prompt |
| commerce | `commerce` (order lists, stock allocation) | `orders.rs` |
| PC / Telegram | `telegram-pc` | — |
| language | `llm-local`, `text-encoder` | — |

## 6. What is installed (2026-11-19)

| Component | Kind | Capabilities | Needs |
| --- | --- | --- | --- |
| `fs` | tool | fs.list, fs.read, fs.search, fs.diff, fs.write, fs.edit, fs.watch / unwatch / watches | fs.read, fs.write; persistent |
| `web` | tool | web.search, web.fetch, knowledge.lookup, api.call, url.watch / unwatch / watches | net; persistent |
| `db` | tool | db.tables, db.query, db.watch / unwatch / watches | db, `runtimes.psql`; persistent |
| `reason` | tool | reason.decide, reason.rules, reason.compare | — |
| `desktop` | tool | desktop.screenshot, click, move, scroll, type, keys, windows, focus, open_app, open_url, ui_elements, click_text, system.status | desktop |
| `tools` | tool | datetime.resolve, table.read, json.validate | fs.read |
| `real-estate` | expert | listing.price (routed like listings), property.search (exclusive) | — |
| `commerce` | expert | orders.allocate (exclusive) | — |
| `telegram-pc` | expert | telegram.handle, telegram.send, telegram.notify_approval, telegram.check | net; persistent |

Shared library for components: `experts-src/acp` (request loop, `Core::call`, events,
permission grant, path checks, backups, HTTP through the OS `curl.exe`, base64, text
normalisation).

**Implementation choices forced by this machine.** There is no C compiler and the Rust
toolchain's `dlltool` cannot build import libraries here, so no crate that compiles C or
uses `windows-sys` builds. Hence: HTTPS through Windows' own `curl.exe` (TLS by the OS);
PostgreSQL through `psql.exe` (set `runtimes.psql`); SQLite is **not available** until a C
compiler is installed; Win32 calls are declared directly in `desktop-tool/src/win.rs`.

**Routing without domain words in the Core.** A manifest's `routing` may declare
`patterns` (regular expressions on the normalised request), `intents` (intent-model
labels) and `exclusive` (the Expert takes the whole request; its output is the answer).
The commerce and real-estate Experts use them; the Core holds none of their vocabulary.

**Derived calculations come from Experts too.** A manifest may declare `derived`
(name, trigger phrases, expression over result fields, unit) and `field_words` (words
naming its fields, any language). "ثم احسب سعر المتر" after a listing runs the
real-estate Expert's `price_in_million * 10000 / area_m2`; the planner holds no field
names. Still in the Core: a few splitting hints in the planner ("سجل عقاري" is a noun,
not "save") and the web console's field labels.

## 7. Telegram setup

1. Create a bot with @BotFather and copy its token. Find your numeric user id (e.g. with
   @userinfobot).
2. Fill `data/secrets/telegram-pc.json` (git-ignored; never commit it):

```json
{"bot_token": "<token>", "allowed_user_id": 123456789,
 "llm": {"provider": "groq", "api_key": "<key>", "model": "openai/gpt-oss-20b"},
 "vision": false}
```

   `provider`: `groq`, `gemini` or `ollama` (local, no key; `base_url` optional). With a
   cloud provider, your messages and tool results (and screenshots when `vision` is true)
   are sent to that service.
3. `aurioun invoke telegram.check "{}"` checks the token without sending anything.
4. `aurioun serve` starts the bot (persistent component). Only your user id, in a private
   chat, is answered. Do not run another program polling the same bot token.

The old `telegram_pc_agent` problems fixed by the rewrite: a model-chosen application
name reached `cmd.exe` (`start "" "<name>"` with `shell=True`); files could be written,
moved or overwritten anywhere without backup; deleting subfolders of `C:\Users` needed one
"yes". Now every action is an Aurioun capability: folders are granted, writes need
approval and are backed up, applications start without a shell, and the audit log keeps
every side effect.
