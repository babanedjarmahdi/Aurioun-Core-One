// Edition gateway: the only door from the network to an Aurioun Core One edition.
//
// ACO's own API binds to 127.0.0.1 and has no authentication (docs/MANAGEMENT_API.md):
// it is built for the machine it runs on. To let a remote caller (the TerraFlow CRM API
// on Vercel, ADR 0017 in the CRM repository) use an edition, this gateway stands in
// front of it:
//
//   - every request is rate-limited per caller IP before auth checks or body parsing;
//   - every request needs `Authorization: Bearer <token>` (constant-time compare) and
//     invalid token attempts are additionally capped by a strict auth-failure lockout;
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
//   ACO_GATEWAY_TOKEN           the shared secret (or ACO_GATEWAY_TOKEN_FILE, a file holding it).
//                               Without one the gateway refuses to start.
//   ACO_GATEWAY_PORT            default 7400
//   ACO_GATEWAY_HOST            default 127.0.0.1 (a tunnel on the same machine connects to it);
//                               0.0.0.0 to listen on every interface
//   ACO_UPSTREAM                default http://127.0.0.1:7312 (the edition's `aurioun serve`)
//   ACO_GATEWAY_MANIFEST        edition manifest for the capability allowlist,
//                               default ../edition.json next to this file, then editions/terraflow/edition.json
//   ACO_GATEWAY_RATE            requests per minute per caller address, default 240
//   ACO_GATEWAY_AUTH_FAIL_RATE  failed auth attempts per minute per caller address before lockout, default 10
//   ACO_GATEWAY_TRUSTED_PROXIES comma-separated proxy IPs allowed to supply X-Forwarded-For
//                               in addition to loopback (127.0.0.1, ::1, ::ffff:127.0.0.1)
//
//   node gateway.mjs                 run
//   node gateway.mjs --new-token F   write a new random token to file F and exit
import { createServer, request as httpRequest } from 'node:http';
import { randomBytes, timingSafeEqual, createHash } from 'node:crypto';
import { existsSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { isIP } from 'node:net';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));

export const DEFAULT_PORT = 7400;
export const DEFAULT_HOST = '127.0.0.1';
export const DEFAULT_UPSTREAM = 'http://127.0.0.1:7312';
export const DEFAULT_RATE = 240;
export const DEFAULT_AUTH_FAIL_RATE = 10;
export const DEFAULT_WINDOW_MS = 60_000;
export const DEFAULT_MAX_BODY = 256 * 1024;
export const DEFAULT_DEADLINE_MS = 30_000;
export const ROUTES = new Set(['GET /v1/health', 'GET /v1/capabilities', 'POST /v1/invoke']);

const LOOPBACK_IPS = new Set(['127.0.0.1', '::1', '::ffff:127.0.0.1']);

/**
 * Normalize an IP address string, unwrapping IPv4-mapped IPv6 addresses.
 */
export function normalizeIp(raw) {
  if (typeof raw !== 'string') return '';
  const ip = raw.trim().toLowerCase();
  if (!ip) return '';
  if (ip.startsWith('::ffff:')) {
    const mapped = ip.slice(7);
    if (isIP(mapped) === 4) return mapped;
  }
  if (ip === '0:0:0:0:0:0:0:1') return '::1';
  return ip;
}

/**
 * Return true when an IP belongs to local loopback (127.0.0.1, ::1, ::ffff:127.0.0.1).
 */
export function isLoopbackIp(raw) {
  if (typeof raw !== 'string') return false;
  const trimmed = raw.trim().toLowerCase();
  if (LOOPBACK_IPS.has(trimmed)) return true;
  return LOOPBACK_IPS.has(normalizeIp(trimmed));
}

/**
 * Parse a comma-separated string or iterable of trusted proxy IPs into a normalized Set.
 */
export function parseTrustedProxies(input) {
  const set = new Set();
  if (!input) return set;
  const items = typeof input === 'string' ? input.split(',') : input;
  for (const item of items) {
    const ip = normalizeIp(String(item));
    if (ip && isIP(ip) !== 0) set.add(ip);
  }
  return set;
}

/**
 * Resolve the rate-limit key for an incoming HTTP request.
 * Only honours X-Forwarded-For when the direct TCP peer is loopback or an explicitly
 * configured trusted proxy, parsing right-to-left conservatively.
 */
export function resolveClientKey(req, { trustLoopback = true, trustedProxies = new Set() } = {}) {
  const peer = normalizeIp(req?.socket?.remoteAddress) || '?';
  const trustedSet = trustedProxies instanceof Set ? trustedProxies : parseTrustedProxies(trustedProxies);
  const isTrustedPeer = (ip) =>
    Boolean(ip && ip !== '?' && ((trustLoopback && isLoopbackIp(ip)) || trustedSet.has(ip)));

  if (!isTrustedPeer(peer)) return peer;

  const xff = req?.headers?.['x-forwarded-for'];
  if (!xff) return peer;
  const raw = Array.isArray(xff) ? xff.join(',') : String(xff);
  if (!raw || raw.length > 2048) return peer;

  const hops = raw.split(',').map((part) => normalizeIp(part));
  if (hops.length > 32) return peer;

  for (let i = hops.length - 1; i >= 0; i -= 1) {
    const hop = hops[i];
    if (!hop || isIP(hop) === 0) return peer;
    if (!isTrustedPeer(hop)) return hop;
  }
  return peer;
}

/**
 * Fixed-window per-key rate counter with bounded cardinality.
 */
export function createWindowCounter({
  limit,
  windowMs = DEFAULT_WINDOW_MS,
  maxEntries = 10_000,
  now = Date.now,
} = {}) {
  if (!Number.isInteger(limit) || limit < 1) {
    throw new RangeError(`limit must be a positive integer, got ${limit}`);
  }
  if (!Number.isFinite(windowMs) || windowMs <= 0) {
    throw new RangeError(`windowMs must be positive, got ${windowMs}`);
  }
  const buckets = new Map();

  function cleanup() {
    const current = now();
    for (const [k, entry] of buckets) {
      if (current - entry.windowStart >= windowMs) buckets.delete(k);
    }
  }

  function prune(current) {
    for (const [k, entry] of buckets) {
      if (current - entry.windowStart >= windowMs) buckets.delete(k);
    }
    while (buckets.size >= maxEntries) {
      const oldestKey = buckets.keys().next().value;
      if (oldestKey === undefined) break;
      buckets.delete(oldestKey);
    }
  }

  function getActive(key, current) {
    const entry = buckets.get(key);
    if (!entry) return null;
    if (current - entry.windowStart >= windowMs) {
      buckets.delete(key);
      return null;
    }
    return entry;
  }

  function hit(key) {
    const current = now();
    const entry = getActive(key, current);
    if (!entry) {
      if (buckets.size >= maxEntries) prune(current);
      buckets.set(key, { windowStart: current, count: 1 });
      return 1 <= limit;
    }
    entry.count += 1;
    return entry.count <= limit;
  }

  function isExceeded(key) {
    const entry = getActive(key, now());
    return entry !== null && entry.count >= limit;
  }

  return { hit, isExceeded, cleanup, buckets };
}

/**
 * Hash a bearer token with SHA-256 for constant-time comparison.
 */
export function hashToken(token) {
  return createHash('sha256').update(token).digest();
}

/**
 * Constant-time check for `Authorization: Bearer <token>`.
 */
export function isAuthorised(req, expectedDigest) {
  const h = req?.headers?.['authorization'];
  if (typeof h !== 'string' || !h.startsWith('Bearer ')) return false;
  const candidate = h.slice(7).trim();
  if (!candidate) return false;
  const given = createHash('sha256').update(candidate).digest();
  return timingSafeEqual(given, expectedDigest);
}

/**
 * Read the gateway bearer token from env or token file.
 */
export function readToken(env = process.env) {
  const direct = env.ACO_GATEWAY_TOKEN?.trim();
  if (direct) return direct;
  const file = env.ACO_GATEWAY_TOKEN_FILE;
  if (file && existsSync(file)) return readFileSync(file, 'utf8').trim();
  return '';
}

/**
 * Load the capability allowlist from the edition manifest.
 */
export function loadAllowlist(manifestPath = process.env.ACO_GATEWAY_MANIFEST) {
  const candidates = [
    manifestPath,
    path.join(here, 'edition.json'),
    path.join(here, '..', '..', 'editions', 'terraflow', 'edition.json'),
  ].filter(Boolean);
  for (const file of candidates) {
    if (!existsSync(file)) continue;
    const m = JSON.parse(readFileSync(file, 'utf8'));
    const caps = m?.gateway?.capabilities;
    if (Array.isArray(caps) && caps.length > 0) {
      return { file, caps: new Set(caps.map(String)) };
    }
  }
  return null;
}

function send(res, status, code, message) {
  const body = JSON.stringify({ error: { code, message } });
  res.writeHead(status, {
    'content-type': 'application/json',
    'content-length': Buffer.byteLength(body),
    'cache-control': 'no-store',
  });
  res.end(body);
}

function readBody(req, maxBody) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let settled = false;
    req.on('data', (c) => {
      if (settled) return;
      size += c.length;
      if (size > maxBody) {
        settled = true;
        reject(Object.assign(new Error('too large'), { status: 413 }));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on('end', () => {
      if (settled) return;
      settled = true;
      resolve(Buffer.concat(chunks));
    });
    req.on('error', (err) => {
      if (settled) return;
      settled = true;
      reject(err);
    });
  });
}

function forwardToUpstream(upstreamUrl, deadlineMs, method, pathname, body) {
  return new Promise((resolve, reject) => {
    const up = httpRequest(
      {
        host: upstreamUrl.hostname,
        port: upstreamUrl.port || 80,
        method,
        path: pathname,
        headers: {
          host: upstreamUrl.host,
          accept: 'application/json',
          ...(body ? { 'content-type': 'application/json', 'content-length': body.length } : {}),
        },
        timeout: deadlineMs,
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

function isJsonContentType(value) {
  const ct = String(value ?? '').trim().toLowerCase();
  return ct === 'application/json' || ct.startsWith('application/json;');
}

/**
 * Create an isolated gateway HTTP server and its rate/auth-budget helpers.
 */
export function createGateway({
  token,
  capabilities,
  upstream = DEFAULT_UPSTREAM,
  rateLimit = DEFAULT_RATE,
  windowMs = DEFAULT_WINDOW_MS,
  authFailureLimit = DEFAULT_AUTH_FAIL_RATE,
  authFailureWindowMs = DEFAULT_WINDOW_MS,
  trustedProxies = [],
  trustLoopback = true,
  maxBody = DEFAULT_MAX_BODY,
  deadlineMs = DEFAULT_DEADLINE_MS,
  now = Date.now,
  authoriser,
  log = (entry) => console.log(JSON.stringify(entry)),
} = {}) {
  if (typeof token !== 'string' || token.length < 32) {
    throw new Error('token must be a string of at least 32 characters');
  }
  const allowedCaps = new Set([...(capabilities ?? [])].map(String));
  if (allowedCaps.size === 0) {
    throw new Error('capabilities must contain at least one capability');
  }

  const upstreamUrl = upstream instanceof URL ? upstream : new URL(upstream);
  const expectedDigest = hashToken(token);
  const trustedProxySet = parseTrustedProxies(trustedProxies);
  const requestBudget = createWindowCounter({ limit: rateLimit, windowMs, now });
  const authFailureBudget = createWindowCounter({ limit: authFailureLimit, windowMs: authFailureWindowMs, now });

  const withinBudget = (clientKey) => requestBudget.hit(clientKey);
  const isAuthBlocked = (clientKey) => authFailureBudget.isExceeded(clientKey);
  const recordAuthFailure = (clientKey) => authFailureBudget.hit(clientKey);
  const clientKeyFor = (req) =>
    resolveClientKey(req, { trustLoopback, trustedProxies: trustedProxySet });
  const checkAuth = authoriser ?? ((req) => isAuthorised(req, expectedDigest));

  const server = createServer(async (req, res) => {
    const started = now();
    const peer = normalizeIp(req?.socket?.remoteAddress) || '?';
    const clientKey = clientKeyFor(req);
    let key = `${req.method ?? '?'} ${req.url ?? '/'}`;
    let status = 0;

    try {
      // Rate-limit and enforce auth-failure lockout BEFORE token comparison or body reading.
      if (!withinBudget(clientKey)) {
        status = 429;
        return send(res, 429, 'RATE_LIMITED', 'too many requests');
      }
      if (isAuthBlocked(clientKey)) {
        status = 429;
        return send(res, 429, 'AUTH_RATE_LIMITED', 'too many failed authentication attempts');
      }
      if (!checkAuth(req)) {
        recordAuthFailure(clientKey);
        status = 401;
        return send(res, 401, 'UNAUTHORISED', 'a valid bearer token is required');
      }

      let url;
      try {
        url = new URL(req.url ?? '/', 'http://gateway');
      } catch {
        status = 400;
        return send(res, 400, 'BAD_REQUEST', 'invalid request URL');
      }
      key = `${req.method} ${url.pathname}`;

      if (!ROUTES.has(key) || url.search !== '') {
        status = 404;
        return send(res, 404, 'NOT_FOUND', 'not available through the gateway');
      }

      let body = null;
      if (req.method === 'POST') {
        if (!isJsonContentType(req.headers['content-type'])) {
          status = 415;
          return send(res, 415, 'UNSUPPORTED_MEDIA_TYPE', 'application/json required');
        }
        const declaredLength = Number(req.headers['content-length']);
        if (Number.isFinite(declaredLength) && declaredLength > maxBody) {
          status = 413;
          return send(res, 413, 'TOO_LARGE', 'the edition did not answer');
        }
        body = await readBody(req, maxBody);
        let parsed;
        try {
          parsed = JSON.parse(body.toString('utf8'));
        } catch {
          status = 400;
          return send(res, 400, 'BAD_REQUEST', 'body is not JSON');
        }
        const capability = parsed?.capability;
        if (typeof capability !== 'string' || !allowedCaps.has(capability)) {
          status = 403;
          return send(res, 403, 'CAPABILITY_NOT_ALLOWED', 'this capability is not offered by the edition gateway');
        }
        // Re-serialise: only capability and input go upstream (no component pinning from outside).
        body = Buffer.from(JSON.stringify({ capability, input: parsed.input ?? {} }));
      }

      const r = await forwardToUpstream(upstreamUrl, deadlineMs, req.method, url.pathname, body);
      status = r.status;
      res.writeHead(r.status, {
        'content-type': 'application/json',
        'content-length': r.body.length,
        'cache-control': 'no-store',
      });
      res.end(r.body);
    } catch (err) {
      status = err?.status ?? 502;
      send(
        res,
        status,
        status === 504 ? 'UPSTREAM_TIMEOUT' : status === 413 ? 'TOO_LARGE' : 'UPSTREAM_UNAVAILABLE',
        'the edition did not answer',
      );
    } finally {
      if (log) {
        // One line per request, without bodies (they hold listing texts).
        log({
          at: new Date(started).toISOString(),
          from: clientKey,
          ...(peer !== clientKey ? { via: peer } : {}),
          route: key,
          status,
          ms: now() - started,
        });
      }
    }
  });

  const cleanupIntervalMs = Math.min(windowMs, authFailureWindowMs);
  const timer = setInterval(() => {
    requestBudget.cleanup();
    authFailureBudget.cleanup();
  }, cleanupIntervalMs);
  timer.unref();
  server.on('close', () => clearInterval(timer));

  return {
    server,
    withinBudget,
    isAuthBlocked,
    recordAuthFailure,
    resolveClientKey: clientKeyFor,
    authorised: checkAuth,
  };
}

function parsePositiveIntEnv(raw, fallback, name) {
  if (raw === undefined || raw === '') return fallback;
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 1) {
    console.error(`${name} must be a positive integer; refusing to start.`);
    process.exit(1);
  }
  return n;
}

function parsePortEnv(raw, fallback) {
  if (raw === undefined || raw === '') return fallback;
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 0 || n > 65535) {
    console.error('ACO_GATEWAY_PORT must be a valid TCP port; refusing to start.');
    process.exit(1);
  }
  return n;
}

function main() {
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

  const token = readToken();
  if (token.length < 32) {
    console.error('ACO_GATEWAY_TOKEN (or ACO_GATEWAY_TOKEN_FILE) must hold a token of at least 32 characters; refusing to start.');
    process.exit(1);
  }

  const allowlist = loadAllowlist();
  if (!allowlist) {
    console.error('No edition manifest with gateway.capabilities found; refusing to start.');
    process.exit(1);
  }

  const port = parsePortEnv(process.env.ACO_GATEWAY_PORT, DEFAULT_PORT);
  const host = process.env.ACO_GATEWAY_HOST ?? DEFAULT_HOST;
  const upstream = process.env.ACO_UPSTREAM ?? DEFAULT_UPSTREAM;
  const rateLimit = parsePositiveIntEnv(process.env.ACO_GATEWAY_RATE, DEFAULT_RATE, 'ACO_GATEWAY_RATE');
  const authFailureLimit = parsePositiveIntEnv(
    process.env.ACO_GATEWAY_AUTH_FAIL_RATE,
    DEFAULT_AUTH_FAIL_RATE,
    'ACO_GATEWAY_AUTH_FAIL_RATE',
  );
  const trustedProxies = parseTrustedProxies(process.env.ACO_GATEWAY_TRUSTED_PROXIES);

  const { server } = createGateway({
    token,
    capabilities: allowlist.caps,
    upstream,
    rateLimit,
    authFailureLimit,
    trustedProxies,
  });

  server.listen(port, host, () => {
    const boundPort = server.address()?.port ?? port;
    console.log(
      JSON.stringify({
        gateway: `http://${host}:${boundPort}`,
        upstream: new URL(upstream).origin,
        manifest: allowlist.file,
        capabilities: [...allowlist.caps],
      }),
    );
  });
}

function isMainModule() {
  if (!process.argv[1]) return false;
  try {
    return realpathSync(fileURLToPath(import.meta.url)) === realpathSync(path.resolve(process.argv[1]));
  } catch {
    return import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
  }
}

if (isMainModule()) {
  main();
}
