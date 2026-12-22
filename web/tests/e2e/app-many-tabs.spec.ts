// Many tabs of the app in one browser: a person who oversees
// many agents keeps a dozen Salsa tabs open in one browser profile, each with its long-lived
// requests (a wait for what changes, a run's events, a thumbnail a desktop is slow to give). Over
// HTTP/1.1 a browser opens at most 6 connections to a host, and a read beyond them waits for one:
// the Live page's for up to a long poll's 25 s (47 s seen with 10 held). The app is served over
// HTTP/2 (ALPN h2), whose one connection every tab shares.
// - With 12 tabs open in one browser context (terminals, a desktop and the Live page), the 11
//   others each holding a long poll of its own, each of the Live page's reads on its timer takes
//   under 1 s, over HTTP/2; the terminals and the desktop stay open beside it. The desktop and every other terminal are on WebSockets
//   (`?transport=wss`), which take an HTTP/1.1 connection of their own (the edge offers no
//   WebSocket over HTTP/2) beside the pages' HTTP/2 one.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, openTarget, panelDrawn, panel, sessionOpen } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

/** The tabs: terminals on dev-ssh, a desktop, and the Live page. */
const TERMINALS = 10;
/** The longest one of the Live page's reads may take. */
const READ_MS = 1_000;

/** How long a held long poll waits (`waiting_get`'s most). */
const WAIT_MS = 25_000;

let desktop: Desktop | null = null;

/** In the page: starts a wait of `ms` for what waits for the person to change, and leaves it
 * going, once it has started. */
async function holdWait(ms: number): Promise<void> {
  const answer = await fetch('/api/v1/me/waiting');
  if (!answer.ok) throw new Error(`waiting: ${answer.status}`);
  const { version } = (await answer.json()) as { version: string };
  void fetch(`/api/v1/me/waiting?after=${encodeURIComponent(version)}&wait_ms=${ms}`);
}

test.afterEach(async () => {
  await desktop?.done();
  desktop = null;
});

/** The Live page's reads of its list since its timings were cleared: each one's time, from when
 * the page asked (a wait for a connection counts), and the protocol it went over. */
function liveReads(page: Page): Promise<{ ms: number; protocol: string }[]> {
  return page.evaluate(() =>
    performance
      .getEntriesByType('resource')
      .filter((e) => new URL(e.name).pathname === '/api/v1/live-sessions')
      .map((e) => ({ ms: Math.round(e.duration), protocol: (e as PerformanceResourceTiming).nextHopProtocol })),
  );
}

test('with 12 tabs of the app open in one browser, each of the Live page reads takes under 1 s, over HTTP/2 @app', async ({ page }) => {
  test.setTimeout(150_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const context = page.context();
  const tabs: Page[] = [];
  for (let i = 0; i < TERMINALS; i++) {
    const tab = await context.newPage();
    tabs.push(tab);
    await openTarget(tab, 'dev-ssh', i % 2 === 0 ? '?transport=wss' : '');
  }
  const screen = await context.newPage();
  tabs.push(screen);
  await openTarget(screen, desktop.target, '?transport=wss');
  await panelDrawn(panel(screen, desktop.target));

  // The 12th tab: the Live page, its first read shown.
  await page.goto(appUrl('live'));
  await expect(page.getByTestId('app-live-count')).toBeVisible();
  expect(context.pages()).toHaveLength(TERMINALS + 2);
  // Each other tab holds a long poll of its own: the inbox's wait, at a wait of its own, since a
  // browser lets only one of several requests for the same URL go at a time (its cache's lock),
  // and the app's tabs all ask the same one.
  await Promise.all(tabs.map((tab, i) => tab.evaluate(holdWait, WAIT_MS - i)));
  // From now: the reads on its timer, while every other tab holds its long poll.
  await page.evaluate(() => {
    performance.setResourceTimingBufferSize(10_000);
    performance.clearResourceTimings();
  });
  await expect.poll(async () => (await liveReads(page)).length, { timeout: 20_000 }).toBeGreaterThanOrEqual(3);
  const reads = await liveReads(page);
  for (const read of reads) expect(read.ms, `a read of the Live page: ${JSON.stringify(reads)}`).toBeLessThan(READ_MS);
  expect(reads.map((r) => r.protocol)).toEqual(reads.map(() => 'h2'));

  // The sessions beside it are still open.
  for (const tab of tabs) await sessionOpen(tab);
  await Promise.all(tabs.map((t) => t.close()));
});
