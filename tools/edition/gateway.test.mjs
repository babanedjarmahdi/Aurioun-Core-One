import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';

import {
  createGateway,
  createWindowCounter,
  isAuthorised,
  isLoopbackIp,
  parseTrustedProxies,
  resolveClientKey,
  hashToken,
} from './gateway.mjs';

const execFileAsync = promisify(execFile);
const VALID_TOKEN = 'test-gateway-token-at-least-32-chars-long-0123456789';
const here = path.dirname(fileURLToPath(import.meta.url));

async function listenOnLoopback(server) {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const addr = server.address();
  return `http://127.0.0.1:${addr.port}`;
}

async function closeServer(server) {
  if (!server?.listening) return;
  await new Promise((resolve) => server.close(resolve));
}

async function startMockUpstream() {
  const received = [];
  const server = createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      const rawBody = Buffer.concat(chunks).toString('utf8');
      received.push({ method: req.method, url: req.url, body: rawBody ? JSON.parse(rawBody) : null });
      const payload = JSON.stringify({ ok: true, route: req.url });
      res.writeHead(200, { 'content-type': 'application/json', 'content-length': Buffer.byteLength(payload) });
      res.end(payload);
    });
  });
  const url = await listenOnLoopback(server);
  return { server, url, received };
}

test('resolveClientKey ignores spoofed X-Forwarded-For from non-loopback untrusted peers', () => {
  assert.equal(isLoopbackIp('127.0.0.1'), true);
  assert.equal(isLoopbackIp('::1'), true);
  assert.equal(isLoopbackIp('::ffff:127.0.0.1'), true);
  assert.equal(isLoopbackIp('198.51.100.42'), false);

  const untrustedReq = {
    socket: { remoteAddress: '198.51.100.42' },
    headers: { 'x-forwarded-for': '203.0.113.99' },
  };
  assert.equal(resolveClientKey(untrustedReq), '198.51.100.42');

  const untrustedSpoofingLoopback = {
    socket: { remoteAddress: '::ffff:198.51.100.42' },
    headers: { 'x-forwarded-for': '127.0.0.1, 203.0.113.99' },
  };
  assert.equal(resolveClientKey(untrustedSpoofingLoopback), '198.51.100.42');
});

test('resolveClientKey extracts X-Forwarded-For conservatively from loopback and trusted proxies', () => {
  for (const peer of ['127.0.0.1', '::1', '::ffff:127.0.0.1']) {
    const req = {
      socket: { remoteAddress: peer },
      headers: { 'x-forwarded-for': '1.2.3.4, 203.0.113.10' },
    };
    assert.equal(resolveClientKey(req), '203.0.113.10');
  }

  // Explicitly configured trusted proxy chain: skips trusted hops from right to left.
  const trustedProxies = parseTrustedProxies('10.0.0.5, ::ffff:10.0.0.6');
  assert.equal(
    resolveClientKey(
      {
        socket: { remoteAddress: '127.0.0.1' },
        headers: { 'x-forwarded-for': '9.9.9.9, 203.0.113.44, 10.0.0.5' },
      },
      { trustedProxies },
    ),
    '203.0.113.44',
  );

  // Direct connection from an explicitly configured non-loopback trusted proxy.
  assert.equal(
    resolveClientKey(
      {
        socket: { remoteAddress: '10.0.0.6' },
        headers: { 'x-forwarded-for': '198.51.100.77' },
      },
      { trustedProxies },
    ),
    '198.51.100.77',
  );

  // Malformed rightmost hop must fall back conservatively to direct peer, never trusting left hops.
  assert.equal(
    resolveClientKey({
      socket: { remoteAddress: '127.0.0.1' },
      headers: { 'x-forwarded-for': '203.0.113.10, not-an-ip' },
    }),
    '127.0.0.1',
  );

  // When trustLoopback is disabled, loopback peer is not allowed to supply X-Forwarded-For.
  assert.equal(
    resolveClientKey(
      {
        socket: { remoteAddress: '127.0.0.1' },
        headers: { 'x-forwarded-for': '203.0.113.10' },
      },
      { trustLoopback: false },
    ),
    '127.0.0.1',
  );
});

test('unauthenticated bursts receive HTTP 429 via withinBudget before auth comparison or body parsing', async (t) => {
  const upstream = await startMockUpstream();
  let authChecks = 0;
  const expectedDigest = hashToken(VALID_TOKEN);
  const gw = createGateway({
    token: VALID_TOKEN,
    capabilities: ['listing.extract'],
    upstream: upstream.url,
    rateLimit: 3,
    authFailureLimit: 50,
    log: null,
    authoriser: (req) => {
      authChecks += 1;
      return isAuthorised(req, expectedDigest);
    },
  });
  const baseUrl = await listenOnLoopback(gw.server);
  t.after(async () => {
    await closeServer(gw.server);
    await closeServer(upstream.server);
  });

  // Burst 5 unauthenticated POST requests with non-JSON body and invalid content-type.
  const statuses = [];
  const codes = [];
  for (let i = 0; i < 5; i += 1) {
    const res = await fetch(`${baseUrl}/v1/invoke`, {
      method: 'POST',
      headers: {
        authorization: 'Bearer wrong-token',
        'content-type': 'text/plain',
      },
      body: 'not-valid-json{{{',
    });
    const json = await res.json();
    statuses.push(res.status);
    codes.push(json.error.code);
  }

  assert.deepEqual(statuses, [401, 401, 401, 429, 429]);
  assert.deepEqual(codes, ['UNAUTHORISED', 'UNAUTHORISED', 'UNAUTHORISED', 'RATE_LIMITED', 'RATE_LIMITED']);
  // Requests 4 and 5 were throttled BEFORE authoriser ran.
  assert.equal(authChecks, 3);
  assert.equal(upstream.received.length, 0);

  // Also verify directly on the request listener that body streams are never read on 429.
  let bodyDataListenerAdded = false;
  const fakeReq = new PassThrough();
  const origOn = fakeReq.on.bind(fakeReq);
  fakeReq.on = (event, fn) => {
    if (event === 'data') bodyDataListenerAdded = true;
    return origOn(event, fn);
  };
  fakeReq.method = 'POST';
  fakeReq.url = '/v1/invoke';
  fakeReq.headers = {
    authorization: `Bearer ${VALID_TOKEN}`,
    'content-type': 'application/json',
  };
  fakeReq.socket = { remoteAddress: '127.0.0.1' };
  fakeReq.push('{"capability":"listing.extract"}');

  let capturedStatus = 0;
  let capturedBody = '';
  const fakeRes = {
    writeHead(s) {
      capturedStatus = s;
    },
    end(chunk) {
      capturedBody = String(chunk ?? '');
    },
  };

  gw.server.emit('request', fakeReq, fakeRes);
  await new Promise((r) => setImmediate(r));
  assert.equal(capturedStatus, 429);
  assert.equal(JSON.parse(capturedBody).error.code, 'RATE_LIMITED');
  assert.equal(authChecks, 3);
  assert.equal(bodyDataListenerAdded, false);
});

test('spoofed X-Forwarded-For does not bypass rate limits for untrusted peers or behind loopback proxy', async (t) => {
  const upstream = await startMockUpstream();

  // Case 1: Untrusted direct peer (trustLoopback: false) rotating X-Forwarded-For every request.
  const untrustedGw = createGateway({
    token: VALID_TOKEN,
    capabilities: ['listing.extract'],
    upstream: upstream.url,
    rateLimit: 2,
    authFailureLimit: 20,
    trustLoopback: false,
    log: null,
  });
  const untrustedUrl = await listenOnLoopback(untrustedGw.server);

  // Case 2: Trusted loopback proxy where attacker prepends rotating leftmost X-Forwarded-For IP
  // while proxy appends the attacker's real IP on the right.
  const proxyGw = createGateway({
    token: VALID_TOKEN,
    capabilities: ['listing.extract'],
    upstream: upstream.url,
    rateLimit: 2,
    authFailureLimit: 20,
    trustLoopback: true,
    log: null,
  });
  const proxyUrl = await listenOnLoopback(proxyGw.server);

  t.after(async () => {
    await closeServer(untrustedGw.server);
    await closeServer(proxyGw.server);
    await closeServer(upstream.server);
  });

  const spoofedStatuses = [];
  for (let i = 1; i <= 3; i += 1) {
    const res = await fetch(`${untrustedUrl}/v1/health`, {
      headers: {
        authorization: `Bearer ${VALID_TOKEN}`,
        'x-forwarded-for': `203.0.113.${i}`,
      },
    });
    spoofedStatuses.push(res.status);
  }
  assert.deepEqual(spoofedStatuses, [200, 200, 429]);

  // Behind loopback proxy: rotating leftmost spoofed IP still hits the rightmost client's bucket.
  const proxyAttackStatuses = [];
  for (let i = 1; i <= 3; i += 1) {
    const res = await fetch(`${proxyUrl}/v1/health`, {
      headers: {
        authorization: `Bearer ${VALID_TOKEN}`,
        'x-forwarded-for': `10.9.9.${i}, 198.51.100.88`,
      },
    });
    proxyAttackStatuses.push(res.status);
  }
  assert.deepEqual(proxyAttackStatuses, [200, 200, 429]);

  // A different real client IP behind the loopback proxy has its own independent budget.
  const otherClientRes = await fetch(`${proxyUrl}/v1/health`, {
    headers: {
      authorization: `Bearer ${VALID_TOKEN}`,
      'x-forwarded-for': '198.51.100.99',
    },
  });
  assert.equal(otherClientRes.status, 200);
});

test('auth-failure budget throttles invalid tokens strictly while valid authorized requests succeed', async (t) => {
  const upstream = await startMockUpstream();
  let currentTime = 1_000_000;
  let authChecks = 0;
  const expectedDigest = hashToken(VALID_TOKEN);

  const gw = createGateway({
    token: VALID_TOKEN,
    capabilities: ['listing.extract'],
    upstream: upstream.url,
    rateLimit: 50,
    authFailureLimit: 3,
    authFailureWindowMs: 60_000,
    trustLoopback: true,
    now: () => currentTime,
    log: null,
    authoriser: (req) => {
      authChecks += 1;
      return isAuthorised(req, expectedDigest);
    },
  });
  const baseUrl = await listenOnLoopback(gw.server);
  t.after(async () => {
    await closeServer(gw.server);
    await closeServer(upstream.server);
  });

  // Attacker client 198.51.100.50 makes 3 failed attempts -> 401 each.
  for (let i = 0; i < 3; i += 1) {
    const res = await fetch(`${baseUrl}/v1/health`, {
      headers: {
        authorization: `Bearer bad-guess-${i}`,
        'x-forwarded-for': '198.51.100.50',
      },
    });
    assert.equal(res.status, 401);
  }
  assert.equal(authChecks, 3);

  // 4th attempt (invalid token) triggers strict auth-failure lockout (429) well under rateLimit=50.
  const lockedInvalid = await fetch(`${baseUrl}/v1/health`, {
    headers: {
      authorization: 'Bearer bad-guess-4',
      'x-forwarded-for': '198.51.100.50',
    },
  });
  assert.equal(lockedInvalid.status, 429);
  assert.equal((await lockedInvalid.json()).error.code, 'AUTH_RATE_LIMITED');
  assert.equal(authChecks, 3);

  // Even presenting the valid token from the locked-out client stays blocked during the window.
  const lockedValid = await fetch(`${baseUrl}/v1/health`, {
    headers: {
      authorization: `Bearer ${VALID_TOKEN}`,
      'x-forwarded-for': '198.51.100.50',
    },
  });
  assert.equal(lockedValid.status, 429);
  assert.equal((await lockedValid.json()).error.code, 'AUTH_RATE_LIMITED');
  assert.equal(authChecks, 3);

  // Meanwhile, a valid client (198.51.100.60) succeeds cleanly even across more calls than authFailureLimit.
  for (let i = 0; i < 8; i += 1) {
    const res = await fetch(`${baseUrl}/v1/invoke`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${VALID_TOKEN}`,
        'content-type': 'application/json',
        'x-forwarded-for': '198.51.100.60',
      },
      body: JSON.stringify({
        capability: 'listing.extract',
        input: { text: 'F3 Algiers' },
        component: 'should-be-stripped',
      }),
    });
    assert.equal(res.status, 200);
  }
  assert.equal(upstream.received.length, 8);
  assert.deepEqual(upstream.received[0].body, {
    capability: 'listing.extract',
    input: { text: 'F3 Algiers' },
  });

  // Disallowed capability returns 403 and does not count as auth failure.
  const forbidden = await fetch(`${baseUrl}/v1/invoke`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${VALID_TOKEN}`,
      'content-type': 'application/json',
      'x-forwarded-for': '198.51.100.60',
    },
    body: JSON.stringify({ capability: 'exec.run', input: {} }),
  });
  assert.equal(forbidden.status, 403);

  // After lockout window expires, previously locked-out IP recovers.
  currentTime += 60_000;
  const recovered = await fetch(`${baseUrl}/v1/health`, {
    headers: {
      authorization: `Bearer ${VALID_TOKEN}`,
      'x-forwarded-for': '198.51.100.50',
    },
  });
  assert.equal(recovered.status, 200);
});

test('createWindowCounter resets on window boundary and bounds bucket map size', () => {
  let now = 1000;
  const counter = createWindowCounter({ limit: 2, windowMs: 100, maxEntries: 3, now: () => now });

  assert.equal(counter.hit('a'), true);
  assert.equal(counter.isExceeded('a'), false);
  assert.equal(counter.hit('a'), true);
  assert.equal(counter.isExceeded('a'), true);
  assert.equal(counter.hit('a'), false);

  counter.hit('b');
  counter.hit('c');
  counter.hit('d');
  assert.ok(counter.buckets.size <= 3);

  now += 100;
  assert.equal(counter.isExceeded('a'), false);
  assert.equal(counter.hit('a'), true);
});

test('CLI --new-token writes a valid token file cleanly when invoked directly', async (t) => {
  const dir = mkdtempSync(path.join(tmpdir(), 'aco-gw-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const tokenFile = path.join(dir, 'gateway-token');

  const { stdout } = await execFileAsync(process.execPath, [
    path.join(here, 'gateway.mjs'),
    '--new-token',
    tokenFile,
  ]);
  assert.match(stdout, /new token written to/);
  const written = readFileSync(tokenFile, 'utf8').trim();
  assert.ok(written.length >= 32);
});

test('CLI startup refuses missing token and boots cleanly with valid env', async (t) => {
  await assert.rejects(
    execFileAsync(process.execPath, [path.join(here, 'gateway.mjs')], {
      env: { ...process.env, ACO_GATEWAY_TOKEN: '', ACO_GATEWAY_TOKEN_FILE: '' },
    }),
    (err) => err.code === 1 && /refusing to start/.test(err.stderr),
  );

  const upstream = await startMockUpstream();
  const child = spawn(process.execPath, [path.join(here, 'gateway.mjs')], {
    env: {
      ...process.env,
      ACO_GATEWAY_TOKEN: VALID_TOKEN,
      ACO_GATEWAY_PORT: '0',
      ACO_GATEWAY_HOST: '127.0.0.1',
      ACO_UPSTREAM: upstream.url,
      ACO_GATEWAY_RATE: '2',
      ACO_GATEWAY_AUTH_FAIL_RATE: '1',
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  t.after(async () => {
    if (!child.killed) child.kill();
    await closeServer(upstream.server);
  });

  const startup = await new Promise((resolve, reject) => {
    let buf = '';
    let errBuf = '';
    const timer = setTimeout(() => reject(new Error(`startup timeout: ${errBuf}`)), 5000);
    child.stdout.on('data', (chunk) => {
      buf += chunk.toString('utf8');
      const nl = buf.indexOf('\n');
      if (nl !== -1) {
        clearTimeout(timer);
        resolve(JSON.parse(buf.slice(0, nl)));
      }
    });
    child.stderr.on('data', (chunk) => {
      errBuf += chunk.toString('utf8');
    });
    child.once('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`exited prematurely (${code}): ${errBuf}`));
    });
  });

  assert.match(startup.gateway, /^http:\/\/127\.0\.0\.1:\d+$/);
  const res = await fetch(`${startup.gateway}/v1/health`, {
    headers: { authorization: `Bearer ${VALID_TOKEN}` },
  });
  assert.equal(res.status, 200);
});
