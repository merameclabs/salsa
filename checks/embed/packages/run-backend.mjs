// Runs backend.ts (checks/embed/packages.sh) on Node, with @salsa/api's built JavaScript as its
// tarball installs it, against a stand-in for Salsa: a `send` that checks each request's DPoP
// headers as Salsa's edge does (the token, and a proof signed by the principal's key for this
// method and URL) and answers as Salsa would. Exits 1, saying what was wrong, when anything is.
//
//   node run-backend.mjs          (in the project that installed the tarball)

import { createHash, createPublicKey, generateKeyPairSync, verify } from 'node:crypto';
import { listTargets, principalKey, refusal, salsa } from './backend.ts';

const BASE = 'https://salsa.example.test/api/v1';
const TOKEN = 'token-of-the-principal';
const { privateKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
const key = principalKey(privateKey.export({ format: 'pem', type: 'pkcs8' }).toString());

const wrong = [];
const target = (name) => ({ name, kind: 'ssh', host: `${name}.lab`, tags: [], connected: true });
const pages = { '': { items: [target('web-1'), target('web-2')], next_cursor: 'c2' }, c2: { items: [target('web-3')], next_cursor: null } };
const seen = [];

/** Checks one request's DPoP headers, as the edge does. */
function checkDpop(method, url, headers) {
  if (headers.get('Authorization') !== `DPoP ${TOKEN}`) wrong.push(`${url}: Authorization is ${headers.get('Authorization')}`);
  const [h, c, s] = (headers.get('DPoP') ?? '').split('.');
  if (s === undefined) return void wrong.push(`${url}: no DPoP proof`);
  const header = JSON.parse(Buffer.from(h, 'base64url').toString());
  const claims = JSON.parse(Buffer.from(c, 'base64url').toString());
  const publicKey = createPublicKey({ key: header.jwk, format: 'jwk' });
  if (!verify('sha256', Buffer.from(`${h}.${c}`), { key: publicKey, dsaEncoding: 'ieee-p1363' }, Buffer.from(s, 'base64url'))) {
    wrong.push(`${url}: the proof's signature doesn't verify with its jwk`);
  }
  if (header.typ !== 'dpop+jwt' || header.alg !== 'ES256' || 'd' in header.jwk) wrong.push(`${url}: the proof's header is ${JSON.stringify(header)}`);
  if (header.jwk.x !== key.jwk.x) wrong.push(`${url}: the proof carries another key`);
  const u = new URL(url);
  if (claims.htm !== method || claims.htu !== u.origin + u.pathname) wrong.push(`${url}: the proof is for ${claims.htm} ${claims.htu}`);
  if (claims.ath !== createHash('sha256').update(TOKEN).digest('base64url')) wrong.push(`${url}: the proof's ath isn't the token's`);
  if (typeof claims.jti !== 'string' || seen.includes(claims.jti)) wrong.push(`${url}: the proof's jti is used again`);
  seen.push(claims.jti);
}

/** Salsa, as far as these calls go. */
async function send(input, init) {
  const url = String(input);
  checkDpop(init.method, url, new Headers(init.headers));
  const u = new URL(url);
  const json = (status, body, type = 'application/json') => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': type } });
  if (u.pathname === '/api/v1/targets' && u.searchParams.get('q') === 'web' && u.searchParams.get('limit') === '50') {
    const page = pages[u.searchParams.get('cursor') ?? ''];
    if (page !== undefined) return json(200, page);
  }
  if (u.pathname === '/api/v1/targets/gone') {
    return json(404, { type: 'about:blank', title: 'Not Found', status: 404, code: 'not_found', detail: 'no such target', retryable: false }, 'application/problem+json');
  }
  wrong.push(`an unexpected request: ${init.method} ${url}`);
  return json(500, {});
}

const api = salsa(BASE, key, TOKEN, send);
const names = (await listTargets(api, 'web')).map((t) => t.name);
if (names.join(' ') !== 'web-1 web-2 web-3') wrong.push(`listTargets gave ${names.join(' ')}, not web-1 web-2 web-3 (two pages)`);
try {
  await api.targetGet('gone');
  wrong.push('targetGet of a target that is gone resolved');
} catch (e) {
  const r = refusal(e);
  if (r.status !== 404 || r.code !== 'not_found') wrong.push(`a refusal is ${JSON.stringify(r)}, not 404 not_found`);
}
if (seen.length !== 3) wrong.push(`Salsa saw ${seen.length} requests, not 3`);
for (const line of wrong) console.error(`FAIL: backend.ts: ${line}`);
if (wrong.length > 0) process.exit(1);
console.log('ok: backend.ts listed the targets over two pages and read a refusal, every request with its DPoP headers');
