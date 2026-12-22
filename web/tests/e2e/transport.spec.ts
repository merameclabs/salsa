import { type Page, expect, test } from '@playwright/test';

import { PROMPT, appUrl, copiedJoinLink, hookOf, openAppShell, screenText, sessionOpen, typeLine, withHook } from './app-helpers.ts';
import { clickXterm, desktopStats, detail, egressShown, openDesktop, pixelsEqualXwd } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds } from './desktop-helpers.ts';
import { blackholeUrl, lastLine } from './helpers.ts';

// The page's two transports. Every other spec runs under the race, so
// mostly over WebTransport; these force one with `?transport=`, and assert it. The fallback runs
// on a server whose UDP socket is bound and never read (`--webtransport blackhole`), as behind a
// firewall that drops UDP. In the app: the old status bar's connection and
// transport are the hook's `net()`, and the session's details show the transport.

test.use({ viewport: { width: 1400, height: 1300 } });

const WEBTRANSPORT = '?transport=webtransport';

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Runs `echo WORD-$((6*7))` and waits for its output line, which the command line can't be. */
async function echoes(page: Page, word: string): Promise<void> {
  await typeLine(page, `echo ${word}-$((6*7))`);
  await expect.poll(() => screenText(page)).toMatch(new RegExp(`^${word}-42$`, 'm'));
}

/** The transport of the shown session's connection; null before one, and undefined before the
 * session (or the hook). */
async function transport(page: Page): Promise<string | null | undefined> {
  await withHook(page);
  return page.evaluate(() => {
    try {
      return window.__salsaAppTest.of().net()?.transport;
    } catch {
      return undefined;
    }
  });
}

test('a terminal opens over WebTransport and takes typing', async ({ page }) => {
  await page.goto(appUrl(WEBTRANSPORT));
  // No transport before a connection: home has no session.
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.locator('salsa-terminal, salsa-desktop')).toHaveCount(0);
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  expect((await hookOf(page).net())?.status).toBe('connected');
  expect(await transport(page)).toBe('webtransport');
  await expect(await detail(page, 'transport')).toHaveText('WebTransport');
  await echoes(page, 'over-webtransport');
});

test('with ?transport=wss the page stays on WSS', async ({ page }) => {
  await openAppShell(page, '?transport=wss');
  expect((await hookOf(page).net())?.status).toBe('connected');
  expect(await transport(page)).toBe('wss');
  await expect(await detail(page, 'transport')).toHaveText('WSS');
  await echoes(page, 'over-wss');
});

test('a vnc desktop opens over WebTransport, over V', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  // V as asked: on the loopback, a LAN, the default would move to passthrough a moment in.
  await openDesktop(page, desktop.target, 'v', WEBTRANSPORT);
  expect(await transport(page)).toBe('webtransport');
  await egressShown(page, 'v');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('v');
  expect(stats.video?.keyframes).toBeGreaterThanOrEqual(1);
  await clickXterm(page);
  await page.keyboard.type('echo typed-over-wt > wt.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desktop.vnc, 'wt.txt', 'typed-over-wt');
});

test('with ?egress=rects a vnc desktop stays lossless over WebTransport', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target, 'rects', WEBTRANSPORT);
  expect(await transport(page)).toBe('webtransport');
  await egressShown(page, 'rects');
  expect((await desktopStats(page)).video).toBeNull();
  await pixelsEqualXwd(page, desktop.vnc);
});

test('a dropped WebTransport connection resumes its session', async ({ page }) => {
  await openAppShell(page, WEBTRANSPORT);
  expect(await transport(page)).toBe('webtransport');
  await echoes(page, 'before');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  const before = await hookOf(page).stats();

  await hookOf(page).dropConnection();
  // The drop is asynchronous; a resume always starts with a diff.
  await expect.poll(async () => (await hookOf(page).stats()).diffs).toBeGreaterThan(before.diffs);
  await expect.poll(async () => (await hookOf(page).net())?.status).toBe('connected');
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  // The resume raced for itself, and nothing sent it elsewhere.
  expect(await transport(page)).toBe('webtransport');
  await echoes(page, 'after');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  const text = await screenText(page);
  expect(text.match(/^after-42$/gm)).toHaveLength(1);
  expect(text.match(/^before-42$/gm)).toHaveLength(1);
});

test('a viewer on WSS joins a session opened over WebTransport', async ({ page }) => {
  await openAppShell(page, WEBTRANSPORT);
  expect(await transport(page)).toBe('webtransport');
  const link = await copiedJoinLink(page);
  const viewer = await page.context().newPage();
  await viewer.goto(`${link}&transport=wss`);
  await sessionOpen(viewer);
  expect((await hookOf(viewer).state())?.role).toBe('viewer');
  expect(await transport(viewer)).toBe('wss');
  await echoes(page, 'shared');
  await expect.poll(() => screenText(viewer)).toMatch(/^shared-42$/m);
  expect(await transport(page)).toBe('webtransport');
});

/** Chromium's console error for a WebTransport handshake that no packet ever answered. */
const ABANDONED_HANDSHAKE =
  /^Failed to establish a connection to https:\/\/127\.0\.0\.1:\d+\/swp: net::ERR_QUIC_PROTOCOL_ERROR\.QUIC_NETWORK_IDLE_TIMEOUT /;

test('where UDP is dropped the page falls back to WSS', async ({ page }) => {
  const errors: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  // No parameter: the race, whose WebTransport gets no answer.
  await page.goto(appUrl('', blackholeUrl()));
  await page.getByTestId('salsa-target-dev-ssh').click();
  await expect.poll(() => transport(page), { timeout: 2000 }).toBe('wss');
  await sessionOpen(page);
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await echoes(page, 'fallback');
  // The loser was closed while it connected, and the page logs nothing for it. Chromium reports
  // the timeout of a QUIC handshake that got no answer four seconds after it began, closed or
  // not (F5's correction): that one message, and no other, may be here if this test
  // took that long.
  expect(errors.filter((e) => !ABANDONED_HANDSHAKE.test(e))).toEqual([]);
});

/** What the app remembers of WebTransport to each edge (transport-memory.ts): edge → when it lost. */
function lost(page: Page): Promise<Record<string, number>> {
  return page.evaluate(() => JSON.parse(localStorage.getItem('salsa.transport.webtransport-lost') ?? '{}') as Record<string, number>);
}

test('where UDP is dropped the browser remembers it, and the next open goes over WSS without the race', async ({ page, context }) => {
  // The race's WebTransport lost here, so the edge is
  // remembered, and a session opened in another tab within the hour is offered none: it connects
  // over WSS without racing (a race it lost again would have written a newer time).
  await page.goto(appUrl('', blackholeUrl()));
  // The edge is the page's own server: the ticket's URL names its host and port.
  const edge = new URL(page.url()).host;
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  expect(await transport(page)).toBe('wss');
  const first = (await lost(page))[edge];
  expect(first, `the edge ${edge} is remembered`).toEqual(expect.any(Number));

  const other = await context.newPage();
  await other.goto(appUrl('', blackholeUrl()));
  await other.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(other);
  expect(await transport(other)).toBe('wss');
  await expect.poll(() => screenText(other)).toContain(PROMPT);
  await echoes(other, 'remembered');
  expect((await lost(other))[edge]).toBe(first);

  // Where WebTransport works, a session's race leaves nothing remembered of its edge.
  await other.goto(appUrl());
  await other.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(other);
  expect(await transport(other)).toBe('webtransport');
  expect(Object.keys(await lost(other))).toEqual([]);
});
