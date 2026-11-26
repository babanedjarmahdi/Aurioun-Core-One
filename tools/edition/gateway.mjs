// Edition gateway: the only door from the network to an Aurioun Core One edition.
//
// ACO's own API binds to 127.0.0.1 and has no authentication (docs/MANAGEMENT_API.md):
// it is built for the machine it runs on. To let a remote caller (the TerraFlow CRM API
// on Vercel, ADR 0017 in the CRM repository) use an edition, this gateway stands in
// front of it:
//
//   - every request needs `Authorization: Bearer <token>` (constant-time compare);
//   - only the edition's read capabilities are reachable: GET /v1/health,
//     GET /v1/capabilities, POST /v1/invoke, and for /v1/invoke only the capabilities
//     listed in the edition manifest's `gateway.capabilities`. Management (install,
//     activate, shutdown, ...), /v1/ask and memory are never forwarded;
//   - request bodies are capped, calls have a deadline, and each caller address gets
//     a request budget per minute;
//   - the request is re-issued to ACO on 127.0.0.1 with ACO's own Host and no Origin,
//     so ACO's caller checks pass and nothing of the outside request leaks through.
//
// No dependencies (Node 18+). Configuration through the environment:
//
//   ACO_GATEWAY_TOKEN       the shared secret (or ACO_GATEWAY_TOKEN_FILE, a file holding it).
//                           Without one the gateway refuses to start.
//   ACO_GATEWAY_PORT        default 7400
//   ACO_GATEWAY_HOST        default 127.0.0.1 (a tunnel on the same machine connects to it);
//                           0.0.0.0 to listen on every interface
//   ACO_UPSTREAM            default http://127.0.0.1:7312 (the edition's `aurioun serve`)
//   ACO_GATEWAY_MANIFEST    edition manifest for the capability allowlist,
//                           default ../edition.json next to this file, then editions/terraflow/edition.json
//   ACO_GATEWAY_RATE        requests per minute per caller address, default 240
//
//   node gateway.mjs                 run
//   node gateway.mjs --new-token F   write a new random token to file F and exit
import { createServer, request as httpRequest } from 'node:http';
import { randomBytes, timingSafeEqual, createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));

if (process.argv[2] === '--new-token') {
  const file = process.argv[3];
  if (!file) {
    console.error('usage: node gateway.mjs --new-token <file>');
    process.exit(2);
  }
  writeFileSync(file, randomBytes(32).toString('base64url') + '\n', { mode: 0o600 });
  console.log(`new token written to ${file}`);
  process.exit(0);
}

function readToken() {
  const direct = process.env.ACO_GATEWAY_TOKEN?.trim();
  if (direct) return direct;
  const file = process.env.ACO_GATEWAY_TOKEN_FILE;
  if (file && existsSync(file)) return readFileSync(file, 'utf8').trim();
  return '';
}

const TOKEN = readToken();
if (TOKEN.length < 32) {
  console.error('ACO_GATEWAY_TOKEN (or ACO_GATEWAY_TOKEN_FILE) must hold a token of at least 32 characters; refusing to start.');
  process.exit(1);
}
const TOKEN_DIGEST = createHash('sha256').update(TOKEN).digest();

const PORT = Number(process.env.ACO_GATEWAY_PORT ?? 7400);
const HOST = process.env.ACO_GATEWAY_HOST ?? '127.0.0.1';
const UPSTREAM = new URL(process.env.ACO_UPSTREAM ?? 'http://127.0.0.1:7312');
const RATE = Number(process.env.ACO_GATEWAY_RATE ?? 240);
const MAX_BODY = 256 * 1024;
const DEADLINE_MS = 30_000;

function loadAllowlist() {
  const candidates = [
    process.env.ACO_GATEWAY_MANIFEST,
    path.join(here, 'edition.json'),
    path.join(here, '..', '..', 'editions', 'terraflow', 'edition.json'),
  ].filter(Boolean);
  for (const file of candidates) {
    if (!existsSync(file)) continue;
    const m = JSON.parse(readFileSync(file, 'utf8'));
    const caps = m?.gateway?.capabilities;
    if (Array.isArray(caps) && caps.length > 0) return { file, caps: new Set(caps.map(String)) };
  }
  console.error('No edition manifest with gateway.capabilities found; refusing to start.');
  process.exit(1);
}
const { file: MANIFEST, caps: CAPABILITIES } = loadAllowlist();

const ROUTES = new Set(['GET /v1/health', 'GET /v1/capabilities', 'POST /v1/invoke']);

function authorised(req) {
  const h = req.headers['authorization'];
  if (typeof h !== 'string' || !h.startsWith('Bearer ')) return false;
  const given = createHash('sha256').update(h.slice(7).trim()).digest();
  return timingSafeEqual(given, TOKEN_DIGEST);
}

const budget = new Map(); // address -> { windowStart, count }
function withinBudget(address) {
  const now = Date.now();
  const b = budget.get(address);
  if (!b || now - b.windowStart >= 60_000) {
    budget.set(address, { windowStart: now, count: 1 });
    return true;
  }
  b.count += 1;
  return b.count <= RATE;
}
setInterval(() => {
  const now = Date.now();
  for (const [k, b] of budget) if (now - b.windowStart >= 60_000) budget.delete(k);
}, 60_000).unref();

function send(res, status, code, message) {
  const body = JSON.stringify({ error: { code, message } });
  res.writeHead(status, { 'content-type': 'application/json', 'content-length': Buffer.byteLength(body), 'cache-control': 'no-store' });
  res.end(body);
}

function readBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on('data', (c) => {
      size += c.length;
      if (size > MAX_BODY) {
        reject(Object.assign(new Error('too large'), { status: 413 }));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on('end', () => resolve(Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

function forward(method, pathname, body) {
  return new Promise((resolve, reject) => {
    const up = httpRequest(
      {
        host: UPSTREAM.hostname,
        port: UPSTREAM.port || 80,
        method,
        path: pathname,
        headers: {
          host: `${UPSTREAM.hostname}:${UPSTREAM.port || 80}`,
          accept: 'application/json',
          ...(body ? { 'content-type': 'application/json', 'content-length': body.length } : {}),
        },
        timeout: DEADLINE_MS,
      },
      (r) => {
        const chunks = [];
        r.on('data', (c) => chunks.push(c));
        r.on('end', () => resolve({ status: r.statusCode ?? 502, body: Buffer.concat(chunks) }));
        r.on('error', reject);
      },
    );
    up.on('timeout', () => up.destroy(Object.assign(new Error('upstream timeout'), { status: 504 })));
    up.on('error', reject);
    if (body) up.write(body);
    up.end();
  });
}

const server = createServer(async (req, res) => {
  const started = Date.now();
  const address = req.socket.remoteAddress ?? '?';
  const url = new URL(req.url ?? '/', 'http://gateway');
  const key = `${req.method} ${url.pathname}`;
  let status = 0;
  try {
    if (!authorised(req)) {
      status = 401;
      return send(res, 401, 'UNAUTHORISED', 'a valid bearer token is required');
    }
    if (!withinBudget(address)) {
      status = 429;
      return send(res, 429, 'RATE_LIMITED', 'too many requests');
    }
    if (!ROUTES.has(key) || url.search !== '') {
      status = 404;
      return send(res, 404, 'NOT_FOUND', 'not available through the gateway');
    }
    let body = null;
    if (req.method === 'POST') {
      if (!String(req.headers['content-type'] ?? '').startsWith('application/json')) {
        status = 415;
        return send(res, 415, 'UNSUPPORTED_MEDIA_TYPE', 'application/json required');
      }
      body = await readBody(req);
      let parsed;
      try {
        parsed = JSON.parse(body.toString('utf8'));
      } catch {
        status = 400;
        return send(res, 400, 'BAD_REQUEST', 'body is not JSON');
      }
      const capability = parsed?.capability;
      if (typeof capability !== 'string' || !CAPABILITIES.has(capability)) {
        status = 403;
        return send(res, 403, 'CAPABILITY_NOT_ALLOWED', 'this capability is not offered by the edition gateway');
      }
      // Re-serialise: only capability and input go upstream (no component pinning from outside).
      body = Buffer.from(JSON.stringify({ capability, input: parsed.input ?? {} }));
    }
    const r = await forward(req.method, url.pathname, body);
    status = r.status;
    res.writeHead(r.status, { 'content-type': 'application/json', 'content-length': r.body.length, 'cache-control': 'no-store' });
    res.end(r.body);
  } catch (err) {
    status = err?.status ?? 502;
    send(res, status, status === 504 ? 'UPSTREAM_TIMEOUT' : status === 413 ? 'TOO_LARGE' : 'UPSTREAM_UNAVAILABLE', 'the edition did not answer');
  } finally {
    // One line per request, without bodies (they hold listing texts).
    console.log(JSON.stringify({ at: new Date().toISOString(), from: address, route: key, status, ms: Date.now() - started }));
  }
});

server.listen(PORT, HOST, () => {
  console.log(
    JSON.stringify({
      gateway: `http://${HOST}:${PORT}`,
      upstream: UPSTREAM.origin,
      manifest: MANIFEST,
      capabilities: [...CAPABILITIES],
    }),
  );
});
