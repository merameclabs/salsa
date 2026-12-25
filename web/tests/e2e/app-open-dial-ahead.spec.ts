// An open from home that knows its connection will be WSS alone:
// the browser remembers that WebTransport doesn't reach this edge (transport-memory.ts,
// as a network that drops UDP teaches it), so the session's WebSocket is dialed while its launch
// is asked, and its ticket goes on it as its `Hello`. Every session's `Open` goes
// right behind its `Proof`, not a round trip later at `Welcome`, and the `Proof` answers the
// `Challenge` the edge sent as the connection stood. Read from the page's own record:
// its net worker's WebSocket frames, decoded with the client's codec (Playwright records a
// WebSocket's, not WebTransport's).

import { type Page, type Route, expect, test } from '@playwright/test';

import { decodeControl, decodeFrames } from '../../packages/client/src/swp/index.ts';
import { appUrl, sessionOpen } from './app-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

/** The launch, whose answer has the ticket (`launch_create` with the page's key). */
const LAUNCH = '/api/v1/launches';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** One WebSocket's control messages, sent and received, in the order the page saw them. */
interface Socket {
  url: string;
  /** `sent Hello`, `received Challenge`, …: channel 0's messages by type. */
  log: string[];
}

/** Records every WebSocket the page (and its net worker) opens. */
function record(page: Page): Socket[] {
  const sockets: Socket[] = [];
  page.on('websocket', (ws) => {
    const socket: Socket = { url: ws.url(), log: [] };
    sockets.push(socket);
    const control = (way: string, payload: string | Buffer) => {
      const bytes = typeof payload === 'string' ? new TextEncoder().encode(payload) : new Uint8Array(payload);
      for (const f of decodeFrames(bytes)) if (f.channel === 0) socket.log.push(`${way} ${decodeControl(f.payload).type}`);
    };
    ws.on('framesent', (f) => control('sent', f.payload));
    ws.on('framereceived', (f) => control('received', f.payload));
  });
  return sockets;
}

/** Opens `name` from home's list, holding its ticket's answer (`hold`) until a WebSocket has been
 * made (at most 10 s): whether the connection was dialed before the ticket came, and the socket
 * that carried the session. Then closes it, which ends its tab. */
async function openHolding(page: Page, sockets: Socket[], name: string, kind: 'SSH' | 'VNC', hold = true, query = ''): Promise<{ dialedFirst: boolean; socket: Socket }> {
  await page.goto(appUrl(`?${query}q=${encodeURIComponent(name)}`));
  await expect(page.getByTestId(`salsa-target-${name}`)).toContainText(kind);
  const before = sockets.length;
  let dialedFirst: boolean | null = null;
  const held = async (route: Route) => {
    const deadline = Date.now() + 10_000;
    while (sockets.length === before && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 20));
    dialedFirst = sockets.length > before;
    await route.continue();
  };
  if (hold) await page.route(`**${LAUNCH}`, held);
  await page.getByTestId(`salsa-target-${name}`).click();
  if (kind === 'SSH') await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  else await expect(page.getByTestId('app-session-desktop')).toHaveAttribute('protocol', 'vnc');
  await sessionOpen(page);
  if (hold) await page.unroute(`**${LAUNCH}`, held);
  await expect(page.getByTestId('app-session-error')).toBeHidden();
  expect(sockets.length - before, 'one connection: the one dialed ahead carried the ticket').toBe(1);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  return { dialedFirst: dialedFirst ?? false, socket: sockets.at(-1)! };
}

/** The session's attachment went behind its Proof, before Welcome came. The connection asked the
 * edge for its Challenge ahead of Hello (`?challenge=early`), and got the one: it may come before
 * the page's Hello or cross it, and the Proof answers it either way. */
function openedWithTheHandshake(socket: Socket, attach: string): void {
  const { log } = socket;
  expect(new URL(socket.url).searchParams.get('challenge'), socket.url).toBe('early');
  expect(log.find((m) => m.startsWith('sent ')), log.join(', ')).toBe('sent Hello');
  expect(log.filter((m) => m === 'received Challenge'), log.join(', ')).toHaveLength(1);
  expect(log.indexOf('received Challenge'), log.join(', ')).toBeLessThan(log.indexOf('sent Proof'));
  const proof = log.indexOf('sent Proof');
  expect(proof, log.join(', ')).toBeGreaterThan(0);
  expect(log.indexOf(`sent ${attach}`), log.join(', ')).toBe(proof + 1);
  expect(log.indexOf('received Welcome'), log.join(', ')).toBeGreaterThan(proof + 1);
  expect(log.filter((m) => m === `sent ${attach}`), 'sent once').toHaveLength(1);
}

test('an SSH and a VNC open from home dial their connection before the ticket comes, and send the Open behind the Proof @app', async ({ page }) => {
  test.setTimeout(90_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const sockets = record(page);

  // A page that forces WSS learns nothing of WebTransport and dials once its ticket comes; its Open
  // goes behind its Proof all the same.
  const first = await openHolding(page, sockets, 'dev-ssh', 'SSH', false, 'transport=wss&');
  openedWithTheHandshake(first.socket, 'Open');

  // This browser has found WebTransport lost to the edge (as the race's memory keeps it): each
  // open's connection is dialed while its ticket is asked.
  await page.addInitScript((host) => {
    localStorage.setItem('salsa.transport.webtransport-lost', JSON.stringify({ [host]: Date.now() }));
  }, new URL(salsaUrl()).host);
  const ssh = await openHolding(page, sockets, 'dev-ssh', 'SSH');
  expect(ssh.dialedFirst).toBe(true);
  openedWithTheHandshake(ssh.socket, 'Open');
  expect(new URL(ssh.socket.url).pathname).toBe('/swp');

  const vnc = await openHolding(page, sockets, desktop.target, 'VNC');
  expect(vnc.dialedFirst).toBe(true);
  openedWithTheHandshake(vnc.socket, 'Open');
});
