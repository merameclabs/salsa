// Helpers shared by the e2e specs. global-setup.ts starts the server and exposes its URL.

import { spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { type Server, createServer } from 'node:http';

import { type APIResponse, type CDPSession, type Page, expect } from '@playwright/test';

import type { TerminalSnapshot as Snapshot } from './hook-types.ts';

/** The test sshd's shell prompt, without its trailing space. */
export const PROMPT = 'salsa-test$';

export function salsaUrl(): string {
  const url = process.env['SALSA_URL'];
  if (!url) throw new Error('SALSA_URL is unset: global-setup.ts starts the server');
  return url;
}

/** A `--dev` server whose UDP socket is bound and never read (`--webtransport blackhole`),
 * as behind a firewall that drops UDP. Its one target is `dev-ssh`. */
export function blackholeUrl(): string {
  const url = process.env['SALSA_BLACKHOLE_URL'];
  if (!url) throw new Error('SALSA_BLACKHOLE_URL is unset: global-setup.ts starts the server');
  return url;
}

/** The second `--dev` server, whose targets are on a russh test server with scripted
 * accounts (kbd-otp, kbd-two, kbd-markup, pw-vault), and whose recordings are `fail_closed`. */
export function authUrl(): string {
  const url = process.env['SALSA_AUTH_URL'];
  if (!url) throw new Error('SALSA_AUTH_URL is unset: global-setup.ts starts the server');
  return url;
}

/** The last non-blank line of `text` (a screen's). */
export function lastLine(text: string): string {
  return text.trimEnd().split('\n').at(-1) ?? '';
}

/** `GET /api/dev/sessions/SESSION/WHAT` of the `--dev` server, answered by the node that holds the
 * session: on a cluster (SALSA_E2E_NODES, `cluster.e2e`) the front's node may not, and answers
 * 404, so each node is asked in turn (SALSA_E2E_DEV_NODES, their own URLs) until one does. The dev
 * endpoints are the tests' hooks, which the relay between nodes doesn't carry. */
export async function devGet(page: Page, session: string, what: 'snapshot' | 'stats'): Promise<APIResponse> {
  const first = await page.request.get(`${salsaUrl()}/api/dev/sessions/${session}/${what}`);
  if (first.status() !== 404) return first;
  for (const node of (process.env['SALSA_E2E_DEV_NODES'] ?? '').split(',').filter(Boolean)) {
    const answer = await page.request.get(`${node}/api/dev/sessions/${session}/${what}`);
    if (answer.status() !== 404) return answer;
  }
  return first;
}

/** The gateway's screen of session `sessionId` (the dev snapshot endpoint). */
export async function gatewaySnapshot(page: Page, sessionId: string): Promise<Snapshot> {
  const response = await devGet(page, sessionId, 'snapshot');
  expect(response.ok()).toBe(true);
  return (await response.json()) as Snapshot;
}

/** A snapshot as JSON, with its keys in one order. */
export function normalize(s: Snapshot): string {
  const { epoch, cols, rows, cursor, alt_screen, lines } = s;
  return JSON.stringify({ epoch, cols, rows, cursor: { x: cursor.x, y: cursor.y, visible: cursor.visible }, alt_screen, lines });
}

// Login mode: global-setup.ts starts the login-mode server at SALSA_LOGIN_URL.

export function loginUrl(): string {
  const url = process.env['SALSA_LOGIN_URL'];
  if (!url) throw new Error('SALSA_LOGIN_URL is unset: global-setup.ts starts the login-mode server');
  return url;
}

/** A registered client: its name and display name, and its loopback callback server. */
export interface App {
  clientId: string;
  name: string;
  port: number;
  server: Server;
}

/** The app's callback: an HTTP server on 127.0.0.1 that answers every request with a page. */
function callbackServer(): Promise<{ port: number; server: Server }> {
  return new Promise((resolve, reject) => {
    const server = createServer((_req, res) => {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
      res.end('<!doctype html><title>app</title><p>back in the app</p>');
    });
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      resolve({ port: typeof address === 'object' && address !== null ? address.port : 0, server });
    });
  });
}

/** Registers a client `ID-HEX`, displayed as `LABEL HEX` (a suffix of its own), with the redirect
 * `http://127.0.0.1/callback`. */
export async function registerApp(id = 'e2e-app', label = 'E2E App'): Promise<App> {
  const bin = process.env['SALSA_E2E_BIN'];
  const state = process.env['SALSA_E2E_LOGIN_STATE'];
  if (!bin || !state) throw new Error('SALSA_E2E_BIN or SALSA_E2E_LOGIN_STATE is unset: global-setup.ts sets them');
  const suffix = randomBytes(4).toString('hex');
  const app = { clientId: `${id}-${suffix}`, name: `${label} ${suffix}`, ...(await callbackServer()) };
  const added = spawnSync(
    bin,
    ['client', 'add', app.clientId, '--redirect-uri', 'http://127.0.0.1/callback', '--display-name', app.name,
      '--state-dir', state],
    { encoding: 'utf8' },
  );
  expect(added.status, added.stderr).toBe(0);
  expect(added.stdout).toMatch(new RegExp(`^added client ${app.clientId} \\(mc-[0-9a-f]{24}\\)\\n$`));
  return app;
}

/** The app's authorization URL, with PKCE and `state`. */
export function authorizeUrl(app: App, state: string): string {
  const verifier = randomBytes(32).toString('base64url');
  const challenge = createHash('sha256').update(verifier).digest('base64url');
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: app.clientId,
    redirect_uri: `http://127.0.0.1:${app.port}/callback`,
    code_challenge: challenge,
    code_challenge_method: 'S256',
    state,
    scope: 'mcp offline_access',
    resource: `${loginUrl()}/mcp`,
  });
  return `${loginUrl()}/oauth/authorize?${query.toString()}`;
}

/**
 * Adds Chromium's virtual authenticator to `page`: a CTAP2 platform authenticator
 * with resident keys and user verification, which approves every request by itself. It lasts for
 * the page, across its navigations, while the returned CDP session stays open: detaching it
 * removes the authenticator.
 */
export async function addVirtualAuthenticator(page: Page): Promise<{ cdp: CDPSession; authenticatorId: string }> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('WebAuthn.enable');
  const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', {
    options: {
      protocol: 'ctap2',
      transport: 'internal',
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });
  return { cdp, authenticatorId };
}

/** What the app's one poller reads (`waiting_get`): the three lists, each null in an answer that
 * says it is as the version the page has, and the cursor of the older ended runs.
 * An answer to a version has, of the runs, those that changed, with every run's id (`run_ids`).
 */
export interface WaitingLists {
  version: string;
  approvals: Record<string, unknown>[] | null;
  sessions: Record<string, unknown>[] | null;
  runs: Record<string, unknown>[] | null;
  ended_cursor?: string | null;
  run_ids?: string[] | null;
}

type WaitingList = 'approvals' | 'sessions' | 'runs';
type ListChange = (items: Record<string, unknown>[]) => Record<string, unknown>[];
const waitingChanges = new WeakMap<Page, Map<WaitingList, ListChange[]>>();

/** The runs `answer` gives in full: as given, or those it changed with the others of `had`, in
 * its `run_ids`' order (none: `had` lacks a run it names). */
function wholeRuns(had: Record<string, unknown>[] | undefined, answer: WaitingLists): Record<string, unknown>[] | null {
  if (answer.runs === null) return had ?? null;
  const ids = answer.run_ids ?? null;
  if (ids === null) return answer.runs;
  const known = new Map((had ?? []).map((r) => [r['id'] as string, r]));
  for (const r of answer.runs) known.set(r['id'] as string, r);
  const runs = ids.map((id) => known.get(id));
  return runs.every((r) => r !== undefined) ? (runs as Record<string, unknown>[]) : null;
}

/** Makes the app's reads of what waits (`waiting_get`, its one poller's)
 * answer `list` as `change` makes it of the server's
 * answer, after the changes this page has already (each list's in the order they came). The
 * version stays the server's, so the page still waits for the server's next change. A change of
 * the runs drops the server's `ended_cursor`: the page has all the runs the test keeps. The runs
 * of an answer that has only those that changed are made whole first, from the server's runs at
 * the version the page asked from, so the page is answered every run the change keeps. */
export async function changeWaiting(page: Page, list: WaitingList, change: ListChange): Promise<void> {
  let changes = waitingChanges.get(page);
  if (changes === undefined) {
    const mine = new Map<WaitingList, ListChange[]>();
    changes = mine;
    waitingChanges.set(page, mine);
    // The server's runs at each version it answered, the newest few.
    const runsAt = new Map<string, Record<string, unknown>[]>();
    await page.route(
      (u) => u.pathname === '/api/v1/me/waiting',
      async (route) => {
        // A read the page gave up (a refresh replaced its wait, or it went elsewhere) fails as the
        // page's own would. A wait can take 25 s: the page may have gone by its answer, and its
        // response with it.
        const response = await route.fetch({ timeout: 60_000 }).catch(() => null);
        if (response === null) return route.abort().catch(() => {});
        if (response.status() !== 200) return route.fulfill({ response }).catch(() => {});
        let body = (await response.json().catch(() => null)) as WaitingLists | null;
        if (body === null) return route.abort().catch(() => {});
        const after = new URL(route.request().url()).searchParams.get('after');
        let runs = wholeRuns(after === null ? undefined : runsAt.get(after), body);
        if (runs === null) {
          // A version this route didn't see the runs of: every list, at once.
          const url = new URL(route.request().url());
          url.searchParams.delete('after');
          url.searchParams.delete('wait_ms');
          const whole = await route.fetch({ url: url.href }).catch(() => null);
          body = whole?.status() === 200 ? ((await whole.json().catch(() => null)) as WaitingLists | null) : null;
          if (body === null) return route.abort().catch(() => {});
          runs = body.runs ?? [];
        }
        runsAt.set(body.version, runs);
        if (runsAt.size > 8) runsAt.delete(runsAt.keys().next().value as string);
        if (body.runs !== null) {
          body.runs = runs;
          body.run_ids = null;
        }
        for (const [name, fns] of mine) {
          const items = body[name];
          if (items !== null) body[name] = fns.reduce((got, fn) => fn(got), items);
        }
        // The server's cursor of the older ended runs is a place in its own list, every test's
        // runs (the suite's on one server, as --dev's person): past the newest 50 of them, the
        // Ended list said `1+` over a test's one run. The runs a test keeps
        // are its own and among the newest, so the page has them all.
        if (mine.has('runs') && body.runs !== null) body.ended_cursor = null;
        return route.fulfill({ response, json: body }).catch(() => {});
      },
    );
  }
  changes.set(list, [...(changes.get(list) ?? []), change]);
}

/** Answers the app's reads of what waits with `lists()` alone, whatever the server has (a list it
 * leaves out is empty). Each read answers after 300 ms, as a wait would once something changed,
 * so the page follows what `lists` gives as it changes. */
export async function stubWaiting(page: Page, lists: () => Partial<Omit<WaitingLists, 'version'>>): Promise<void> {
  await page.route(
    (u) => u.pathname === '/api/v1/me/waiting',
    async (route) => {
      if (new URL(route.request().url()).searchParams.has('after')) await new Promise((r) => setTimeout(r, 300));
      const { approvals = [], sessions = [], runs = [] } = lists();
      const version = createHash('sha256').update(JSON.stringify([approvals, sessions, runs])).digest('hex').slice(0, 16);
      return route.fulfill({ json: { version, approvals, sessions, runs } }).catch(() => {});
    },
  );
}

/** The app's next answer of what waits whose lists `matches`, and its render: call it before what
 * should change them, and await it after (an answer comes only once something changed). An answer
 * has only what changed from the page's version: the lists it is matched on are the server's
 * whole lists, read once at the first answer and changed by each. */
export async function waitingAnswer(page: Page, matches: (w: WaitingLists & { approvals: Record<string, unknown>[]; sessions: Record<string, unknown>[]; runs: Record<string, unknown>[] }) => boolean, timeout = 15_000): Promise<void> {
  let had: { approvals: Record<string, unknown>[]; sessions: Record<string, unknown>[]; runs: Record<string, unknown>[] } | null = null;
  await page.waitForResponse(
    async (r) => {
      if (new URL(r.url()).pathname !== '/api/v1/me/waiting' || r.status() !== 200) return false;
      const w = (await r.json().catch(() => null)) as WaitingLists | null;
      if (w === null || (w.approvals === null && w.sessions === null && w.runs === null)) return false;
      if (had === null) {
        const whole = await page.request.get(new URL('/api/v1/me/waiting', r.url()).href).catch(() => null);
        const lists = whole?.ok() ? ((await whole.json().catch(() => null)) as WaitingLists | null) : null;
        if (lists === null) return false;
        had = { approvals: lists.approvals ?? [], sessions: lists.sessions ?? [], runs: lists.runs ?? [] };
      }
      const now = { approvals: w.approvals ?? had.approvals, sessions: w.sessions ?? had.sessions, runs: wholeRuns(had.runs, w) ?? had.runs };
      had = now;
      return matches({ ...w, ...now });
    },
    { timeout },
  );
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
}
