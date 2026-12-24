// Tickets and proof of possession in the browser. The page connects only when it
// launches: each attachment POSTs a launch, redeems the code with the page's public key, and opens
// a WebSocket whose first frame carries the ticket. These tests record every request and WebSocket
// the page (and its net worker) makes, read codes from the redeem requests and tickets from the
// first frames (the worker's response bodies aren't visible, F3), and decode frames with the
// client's own codec. In the app: each element launches through the
// contract's `launch_create` (`POST /api/v1/launches`) and redeems through `ticket_redeem`
// (`POST /api/v1/tickets`), which the old page's `/api/launch` and `/api/ticket` were.

import { type Page, expect, test } from '@playwright/test';

import { type ControlMessage, decodeControl, decodeFrames } from '../../packages/client/src/swp/index.ts';
import {
  PROMPT,
  appSignedIn,
  appUrl,
  copiedJoinLink,
  hookOf,
  openAppShell,
  popKeyOf,
  screenText,
  sessionOpen,
  typeLine,
} from './app-helpers.ts';
import { lastLine, loginUrl } from './helpers.ts';

const LAUNCH = '/api/v1/launches';
const REDEEM = '/api/v1/tickets';

interface Recorded {
  url: string;
  method: string;
  body: string | null;
}

interface Socket {
  url: string;
  sent: ControlMessage[];
  received: ControlMessage[];
}

/** The control messages in one WebSocket message. */
function control(payload: string | Buffer): ControlMessage[] {
  const bytes = typeof payload === 'string' ? new TextEncoder().encode(payload) : new Uint8Array(payload);
  return decodeFrames(bytes)
    .filter((f) => f.channel === 0)
    .map((f) => decodeControl(f.payload));
}

/** These pages stay on WSS (`?transport=wss`): the tests read the frames the page
 * sends, and Playwright records a WebSocket's and has no such hook for WebTransport. */
const WSS = '?transport=wss';

/** Records every request and WebSocket of `page`, its worker's included. */
function record(page: Page): { requests: Recorded[]; sockets: Socket[] } {
  const requests: Recorded[] = [];
  const sockets: Socket[] = [];
  page.on('request', (r) => requests.push({ url: r.url(), method: r.method(), body: r.postData() }));
  page.on('websocket', (ws) => {
    const socket: Socket = { url: ws.url(), sent: [], received: [] };
    sockets.push(socket);
    ws.on('framesent', (f) => socket.sent.push(...control(f.payload)));
    ws.on('framereceived', (f) => socket.received.push(...control(f.payload)));
  });
  return { requests, sockets };
}

/** The JSON bodies of the POSTs to `path`, in order. */
function posts(requests: Recorded[], path: string): Record<string, unknown>[] {
  return requests
    .filter((r) => r.method === 'POST' && new URL(r.url).pathname === path)
    .map((r) => JSON.parse(r.body ?? 'null') as Record<string, unknown>);
}

/** The ticket in a WebSocket's first frame, a Hello. */
function helloTicket(socket: Socket): string {
  const first = socket.sent[0];
  if (first?.type !== 'Hello') throw new Error(`the first frame is ${first?.type}, not Hello`);
  return first.ticket ?? '';
}

/** The shown session's id, from the hook. */
async function sessionId(page: Page): Promise<string> {
  const id = (await hookOf(page).state())?.session ?? '';
  expect(id).toMatch(/^s-[0-9a-f]{24}$/);
  return id;
}

test('the page connects only when it launches, with a ticket from a one-time code', async ({ page }) => {
  const { requests, sockets } = record(page);
  await page.goto(appUrl(WSS));
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  // Idle: no session, and no connection.
  await expect(page.locator('salsa-terminal, salsa-desktop')).toHaveCount(0);
  expect(sockets).toEqual([]);
  expect(posts(requests, LAUNCH)).toEqual([]);

  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  await expect.poll(async () => (await hookOf(page).net())?.status).toBe('connected');

  // One launch, then one redeem with a 43-character code and exactly the public JWK.
  expect(posts(requests, LAUNCH)).toEqual([{ target: 'dev-ssh' }]);
  const redeems = posts(requests, REDEEM);
  expect(redeems).toHaveLength(1);
  const { code, jwk } = redeems[0] as { code: string; jwk: Record<string, string> };
  expect(code).toMatch(/^[A-Za-z0-9_-]{43}$/);
  expect(Object.keys(jwk).sort()).toEqual(['crv', 'kty', 'x', 'y']);
  expect([jwk['kty'], jwk['crv']]).toEqual(['EC', 'P-256']);
  const launchAt = requests.findIndex((r) => new URL(r.url).pathname === LAUNCH);
  const redeemAt = requests.findIndex((r) => new URL(r.url).pathname === REDEEM);
  expect(launchAt).toBeLessThan(redeemAt);

  // One WebSocket, to /swp, whose query asks for the Challenge ahead of Hello and nothing else:
  // Hello with the ticket, then a Proof for the Challenge.
  expect(sockets).toHaveLength(1);
  const socket = sockets[0]!;
  const url = new URL(socket.url);
  expect([url.pathname, url.search]).toEqual(['/swp', '?challenge=early']);
  expect(socket.received.filter((m) => m.type === 'Challenge')).toHaveLength(1);
  const ticket = helloTicket(socket);
  expect(ticket.startsWith('v4.public.')).toBe(true);
  expect(socket.received.some((m) => m.type === 'Challenge')).toBe(true);
  const proof = socket.sent.find((m) => m.type === 'Proof');
  expect(proof?.type === 'Proof' ? proof.signature.length : 0).toBe(64);
  expect(socket.sent.findIndex((m) => m.type === 'Proof')).toBe(1);

  // Neither the code nor the ticket is in a URL or the page's storage.
  for (const secret of [code, ticket, 'v4.public.']) {
    for (const u of [...requests.map((r) => r.url), ...sockets.map((s) => s.url)]) {
      expect(u.includes(secret), `${u} holds a secret`).toBe(false);
    }
    const stored = await page.evaluate(
      () => `${JSON.stringify({ ...localStorage })}${JSON.stringify({ ...sessionStorage })}${document.cookie}`,
    );
    expect(stored.includes(secret)).toBe(false);
  }
});

test("the proof-of-possession key can't be exported", async ({ page }) => {
  // An element makes its key at its first open.
  await openAppShell(page);
  expect(await popKeyOf(page)).toEqual({
    extractable: false,
    algorithm: 'ECDSA',
    namedCurve: 'P-256',
    usages: ['sign'],
    exportError: 'InvalidAccessError',
  });
});

test('a dropped connection resumes with a fresh ticket and the same key', async ({ page }) => {
  const { requests, sockets } = record(page);
  await openAppShell(page, WSS);
  await typeLine(page, 'seq 1 30');
  await expect.poll(() => screenText(page)).toMatch(/^30$/m);
  const id = await sessionId(page);
  const opened = sockets[0]!.received.find((m) => m.type === 'Opened');
  const viewerId = opened?.type === 'Opened' ? opened.viewer_id : '';
  expect(viewerId).toMatch(/^v-/);

  await hookOf(page).dropConnection();
  await expect.poll(() => sockets.length).toBe(2);
  await expect.poll(async () => (await hookOf(page).net())?.status).toBe('connected');
  await sessionOpen(page);

  const launches = posts(requests, LAUNCH);
  expect(launches).toEqual([{ target: 'dev-ssh' }, { resume: id, viewer: viewerId }]);
  const redeems = posts(requests, REDEEM);
  expect(redeems).toHaveLength(2);
  expect(redeems[1]!['jwk']).toEqual(redeems[0]!['jwk']);
  expect(helloTicket(sockets[1]!)).not.toEqual(helloTicket(sockets[0]!));

  await typeLine(page, 'echo after-drop');
  await expect.poll(async () => (await screenText(page)).match(/^after-drop$/gm)?.length ?? 0).toBe(1);
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  expect((await screenText(page)).match(/^after-drop$/gm)).toHaveLength(1);
});

test('a join link joins with a ticket of its own', async ({ page }) => {
  const a = record(page);
  await openAppShell(page, WSS);
  const id = await sessionId(page);
  const link = await copiedJoinLink(page);
  expect(new URL(link).pathname).toBe(`/app/sessions/${id}`);

  const other = await page.context().newPage();
  const b = record(other);
  await other.goto(`${link}&transport=wss`);
  await sessionOpen(other);
  expect((await hookOf(other).state())?.role).toBe('viewer');
  expect(posts(b.requests, LAUNCH)).toEqual([{ join: id }]);
  const jwkA = posts(a.requests, REDEEM)[0]!['jwk'];
  const jwkB = posts(b.requests, REDEEM)[0]!['jwk'];
  expect(jwkB).not.toEqual(jwkA);
});

test("a page whose sign-in ended can't launch", async ({ browser }) => {
  const page = await appSignedIn(browser, 'alice@example.test');
  const { requests, sockets } = record(page);
  const launched: number[] = [];
  page.on('response', (r) => {
    if (new URL(r.url()).pathname === LAUNCH) launched.push(r.status());
  });
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  expect(await page.evaluate(() => fetch('/auth/logout', { method: 'POST' }).then((r) => r.status))).toBe(204);
  await page.getByTestId('salsa-target-dev-ssh').click();
  // The app finds the browser signed out, and goes to sign-in.
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  expect(new URL(page.url()).origin).toBe(new URL(appUrl('', loginUrl())).origin);
  // No launch was granted, and no connection made; the contract's launch is refused.
  expect(launched.every((s) => s === 401)).toBe(true);
  expect(sockets).toEqual([]);
  const refused = await page.evaluate(async (path) => {
    const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ target: 'dev-ssh' }) });
    return { status: r.status, code: ((await r.json()) as { code: string }).code };
  }, LAUNCH);
  expect(refused).toEqual({ status: 401, code: 'unauthenticated' });
  expect(requests.length).toBeGreaterThan(0);
  await page.context().close();
});
