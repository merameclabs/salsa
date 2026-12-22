// The app's ticket source: a launch then a redeem, and its TicketError
// codes, against @salsa/api over a stand-in fetch and a stand-in TicketError.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { createApi } from '@salsa/api';

import { ticketSource } from './tickets.ts';

class StandInTicketError extends Error {
  readonly code: string;
  constructor(code: string, message?: string) {
    super(message);
    this.code = code;
  }
}

const JWK = { kty: 'EC', crv: 'P-256', x: 'x'.repeat(43), y: 'y'.repeat(43) } as const;
const TICKET = { ticket: 'v4.public.t', url: 'wss://h/swp', edge: 'e-1', expires_at: '2026-11-22T00:00:00Z', webtransport: null };

function problem(status: number, code: string): Response {
  const body = { type: 'about:blank', title: 'X', status, detail: `${code} detail`, code, retryable: code === 'busy' || code === 'store_away', errors: null };
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/problem+json' } });
}

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } });
}

function server(...answers: Array<Response | Error>) {
  const sent: Array<{ url: string; body: unknown }> = [];
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    sent.push({ url: String(input), body: init?.body === undefined ? undefined : JSON.parse(String(init.body)) });
    const next = answers.shift();
    if (next === undefined) throw new Error('no answer left');
    if (next instanceof Error) throw next;
    return next;
  }) as typeof globalThis.fetch;
  return { api: createApi({ fetch }), sent };
}

async function code(promise: Promise<unknown>): Promise<string> {
  try {
    await promise;
  } catch (e) {
    assert.ok(e instanceof StandInTicketError, `${String(e)}`);
    return e.code;
  }
  assert.fail('resolved');
}

test("the app's ticket source launches then redeems, and maps each failure to its TicketError code", async () => {
  const signal = new AbortController().signal;
  // Each request's launch body, then the redeem with the browser's key; the answer is the Ticket.
  const { api, sent } = server(json({ code: 'c1', expires_at: 'x' }), json(TICKET), json({ code: 'c2', expires_at: 'x' }), json(TICKET), json({ code: 'c3', expires_at: 'x' }), json(TICKET));
  const source = ticketSource(api, StandInTicketError);
  const got = await source({ kind: 'open', target: 'dev-ssh', jwk: JWK }, signal);
  assert.deepEqual(got, { ticket: 'v4.public.t', url: 'wss://h/swp', fallback_url: null, edge: 'e-1', webtransport: null });
  await source({ kind: 'join', session: 's-1', jwk: JWK }, signal);
  await source({ kind: 'resume', session: 's-1', viewer: 'v-1', jwk: JWK }, signal);
  // A ticket to the session's node's own URL keeps the instance's beside it.
  const direct = { ...TICKET, url: 'wss://n3.h/swp', fallback_url: 'wss://h/swp' };
  const node = server(json({ code: 'c9', expires_at: 'x' }), json(direct));
  assert.deepEqual(await ticketSource(node.api, StandInTicketError)({ kind: 'join', session: 's-1', jwk: JWK }, signal), {
    ticket: 'v4.public.t',
    url: 'wss://n3.h/swp',
    fallback_url: 'wss://h/swp',
    edge: 'e-1',
    webtransport: null,
  });
  assert.deepEqual(sent.map((s) => [s.url, s.body]), [
    ['/api/v1/launches', { target: 'dev-ssh' }],
    ['/api/v1/tickets', { code: 'c1', jwk: JWK }],
    ['/api/v1/launches', { join: 's-1' }],
    ['/api/v1/tickets', { code: 'c2', jwk: JWK }],
    ['/api/v1/launches', { resume: 's-1', viewer: 'v-1' }],
    ['/api/v1/tickets', { code: 'c3', jwk: JWK }],
  ]);

  // Invisible monitoring: an unlisted source's join asks for one; its open and resume are as ever.
  const unlisted = server(json({ code: 'c4', expires_at: 'x' }), json(TICKET), json({ code: 'c5', expires_at: 'x' }), json(TICKET));
  const watching = ticketSource(unlisted.api, StandInTicketError, () => {}, null, true);
  await watching({ kind: 'join', session: 's-1', jwk: JWK }, signal);
  await watching({ kind: 'resume', session: 's-1', viewer: 'v-1', jwk: JWK }, signal);
  assert.deepEqual(
    unlisted.sent.filter((s) => s.url === '/api/v1/launches').map((s) => s.body),
    [{ join: 's-1', unlisted: true }, { resume: 's-1', viewer: 'v-1' }],
  );

  // The failures.
  let signedOut = 0;
  const refused: string[] = [];
  const open = { kind: 'open', target: 'lab-ssh', jwk: JWK } as const;
  const join = { kind: 'join', session: 's-x', jwk: JWK } as const;
  const resume = { kind: 'resume', session: 's-x', viewer: 'v', jwk: JWK } as const;
  const check = async (request: Parameters<ReturnType<typeof ticketSource>>[0], want: string, ...answers: Array<Response | Error>) => {
    const { api } = server(...answers);
    const told = (r: Parameters<ReturnType<typeof ticketSource>>[0]) => {
      signedOut += 1;
      refused.push(r.kind);
    };
    assert.equal(await code(ticketSource(api, StandInTicketError, told)(request, signal)), want);
  };
  await check(open, 'unknown_target', problem(404, 'not_found'));
  await check(join, 'unknown_session', problem(404, 'not_found'));
  await check(resume, 'unknown_session', problem(404, 'not_found'));
  await check(open, 'unauthenticated', problem(401, 'unauthenticated'));
  assert.equal(signedOut, 1, 'a launch that finds the browser signed out says so');
  // ...with the request it refused: an open's or a join's tab has no session to keep (its tab goes).
  await check(join, 'unauthenticated', problem(401, 'unauthenticated'));
  assert.deepEqual(refused, ['open', 'join']);
  await check(open, 'busy', problem(503, 'busy'));
  // The server's store is away: its own code, which a resume retries.
  await check(open, 'store_away', problem(503, 'store_away'));
  await check(resume, 'store_away', problem(503, 'store_away'));
  // An admin's watch whose step-up was declined (step-up for recordings and live monitoring).
  await check(join, 'step_up_required', problem(403, 'step_up_required'));
  await check(open, 'launch_failed', problem(403, 'forbidden'));
  await check(open, 'launch_failed', problem(500, 'internal'));
  await check(open, 'launch_failed', new TypeError('Failed to fetch'));
  // The redeem's failures, its 401 included.
  await check(open, 'launch_failed', json({ code: 'c', expires_at: 'x' }), problem(401, 'unauthenticated'));
  await check(open, 'launch_failed', json({ code: 'c', expires_at: 'x' }), problem(400, 'invalid_request'));
  await check(open, 'launch_failed', json({ code: 'c', expires_at: 'x' }), new TypeError('Failed to fetch'));
  assert.equal(signedOut, 2, "the redeem's 401 isn't a sign-out");

  // An aborted call rejects as it is.
  const aborted = new AbortController();
  aborted.abort();
  const abort = new DOMException('aborted', 'AbortError');
  const { api: a2 } = server(abort);
  await assert.rejects(ticketSource(a2, StandInTicketError)(open, aborted.signal), (e) => e === abort);
});

test("a resume that finds the browser signed out waits for its sign-in, then launches again", async () => {
  const resume = { kind: 'resume', session: 's-1', viewer: 'v-1', jwk: JWK } as const;
  // Signed out once, then in again: the second launch's ticket.
  const { api, sent } = server(problem(401, 'unauthenticated'), json({ code: 'c1', expires_at: 'x' }), json(TICKET));
  let signedOut = 0;
  let signIn: () => void = () => {};
  const waits: AbortSignal[] = [];
  const whenSignedIn = (signal: AbortSignal) => {
    waits.push(signal);
    return new Promise<void>((resolve) => (signIn = resolve));
  };
  const source = ticketSource(api, StandInTicketError, () => (signedOut += 1), whenSignedIn);
  const got = source(resume, new AbortController().signal);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(signedOut, 1);
  assert.equal(waits.length, 1, 'it waits for the sign-in');
  assert.equal(sent.length, 1, 'and launches nothing meanwhile');
  signIn();
  assert.deepEqual(await got, { ticket: 'v4.public.t', url: 'wss://h/swp', fallback_url: null, edge: 'e-1', webtransport: null });
  assert.deepEqual(sent.map((s) => s.url), ['/api/v1/launches', '/api/v1/launches', '/api/v1/tickets']);

  // An open or a join still fails at once; so does a resume with nothing to wait on.
  for (const [request, wait] of [
    [{ kind: 'open', target: 'dev-ssh', jwk: JWK }, whenSignedIn],
    [{ kind: 'join', session: 's-1', jwk: JWK }, whenSignedIn],
    [resume, null],
  ] as const) {
    const { api: a } = server(problem(401, 'unauthenticated'));
    assert.equal(await code(ticketSource(a, StandInTicketError, () => {}, wait)(request, new AbortController().signal)), 'unauthenticated');
  }

  // Given up while it waits: it rejects as the wait does.
  const { api: a3 } = server(problem(401, 'unauthenticated'));
  const abort = new AbortController();
  const real = await import('./signed-in.ts');
  real.setSignedIn(false);
  const waiting = ticketSource(a3, StandInTicketError, () => {}, real.whenSignedIn)(resume, abort.signal);
  await new Promise((resolve) => setTimeout(resolve, 0));
  abort.abort(new DOMException('aborted', 'AbortError'));
  await assert.rejects(waiting, (e) => e instanceof DOMException && e.name === 'AbortError');
  real.setSignedIn(true);
});
