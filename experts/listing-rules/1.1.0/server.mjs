// listing-rules Expert: ACP v1 server (JSON lines on stdin/stdout).
// Deterministic extraction of area, price, phone, location, deed and property type from
// Arabic / Darija / French listing text. The rule engine is imported lazily on first use.
import readline from 'node:readline';
import { readFileSync } from 'node:fs';

const COMPONENT = 'listing-rules';
// The version in component.json of the working directory (the Core starts components in
// their version directory), so the reported identity always matches the manifest.
const VERSION = (() => { try { return JSON.parse(readFileSync('component.json', 'utf8')).version; } catch { return '1.1.0'; } })();
const CAPABILITY = 'listing.extract';
const MAX_BATCH = 256;

let runtime = null;

class AcpError extends Error {
  constructor(code, message, retryable = false) {
    super(message);
    this.code = code;
    this.retryable = retryable;
  }
}

async function load() {
  if (runtime) return 0;
  const t0 = performance.now();
  const { createMlmRuntime } = await import('./lib/mlm/src/index.js');
  runtime = createMlmRuntime();
  return Number((performance.now() - t0).toFixed(1));
}

async function extract(input) {
  const texts = input && input.texts;
  if (!Array.isArray(texts) || !texts.every((t) => typeof t === 'string')) {
    throw new AcpError('INVALID_INPUT', 'expected {"texts": [string, ...]}');
  }
  if (texts.length > MAX_BATCH) throw new AcpError('INVALID_INPUT', `batch too large (${texts.length} > ${MAX_BATCH})`);
  await load();
  const extractions = [];
  for (const text of texts) {
    const r = await runtime.extract({ name: '', description: text });
    extractions.push({
      property_type: r.property_type,
      status: r.status,
      deed_type: r.deed_type,
      location: r.location,
      area_m2: r.area_m2,
      price_in_million: r.price_in_million,
      price_per_meter: r.price_per_meter,
      phone: r.phone,
      confidence: r._mlm.confidence,
    });
  }
  return { extractions };
}

async function handle(req) {
  switch (req.op) {
    case 'hello':
      return { component: COMPONENT, version: VERSION, protocol: 1, capabilities: [CAPABILITY] };
    case 'health':
      return {
        status: runtime ? 'ready' : 'idle',
        loaded: Boolean(runtime),
        rss_mb: Number((process.memoryUsage().rss / 2 ** 20).toFixed(1)),
      };
    case 'load':
      return { loaded: true, load_ms: await load() };
    case 'unload':
      runtime = null; // modules stay cached by Node; there is no model memory to free
      return { loaded: false };
    case 'invoke':
      if (req.capability !== CAPABILITY) throw new AcpError('UNKNOWN_CAPABILITY', `unknown capability: ${req.capability}`);
      return extract(req.input);
    case 'shutdown':
      return {};
    default:
      throw new AcpError('BAD_REQUEST', `unknown op: ${req.op}`);
  }
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
for await (const raw of rl) {
  const line = raw.trim();
  if (!line) continue;
  let id = null;
  let op = null;
  let resp;
  try {
    let req;
    try {
      req = JSON.parse(line);
    } catch (e) {
      throw new AcpError('BAD_REQUEST', `invalid JSON: ${e.message}`);
    }
    if (!req || typeof req !== 'object' || Array.isArray(req)) throw new AcpError('BAD_REQUEST', 'request must be a JSON object');
    id = req.id ?? null;
    op = req.op;
    resp = { id, ok: true, result: await handle(req) };
  } catch (e) {
    const known = e instanceof AcpError;
    resp = {
      id,
      ok: false,
      error: { code: known ? e.code : 'INTERNAL', message: known ? e.message : `${e.name}: ${e.message}`, retryable: known ? e.retryable : true },
    };
  }
  process.stdout.write(`${JSON.stringify(resp)}\n`);
  if (op === 'shutdown') break;
}
process.exit(0);
