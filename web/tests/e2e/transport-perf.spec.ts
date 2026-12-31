import { writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, closeShown, hookOf } from './app-helpers.ts';
import { summary } from './desktop-helpers.ts';
import { blackholeUrl } from './helpers.ts';

// The race in Chromium (`measure browser`): 20 opens of dev-ssh under the
// race, 10 with `?transport=wss`, 10 with `?transport=webtransport`, and 10 under the race on the
// black-hole server, where WebTransport gets no answer. Each open is timed in the page, from the
// click on the target to `session-status` reading `open` (in the app: from the
// click on its link on home to `app-session-status` reading Open, each open a new session element,
// closed with its Close; the page's query forces the transport). With SALSA_TRANSPORT_PERF_OUT set, it
// writes {"race": {"n", "webtransport"}, "open_ms": {"wss", "webtransport"}, "fallback_open_ms",
// "fallback_added_ms"} there (checks/28-webtransport/browser-perf.sh); without it, it only checks that it ran.
//
// The app remembers an edge whose WebTransport lost the race, and offers its sessions none for an
// hour (transport-memory.ts). So the fallback's opens each
// start with nothing remembered, and time the race as a browser's first open there runs it; and 10
// more on the black-hole server, with the loss remembered, are what each later open there costs:
// "remembered_open_ms", and "remembered_added_ms" over WSS's.

const RACED = 20;
const FORCED = 10;

/** One open of dev-ssh on `page`: how long it took, and the transport it ended on. Then the
 * session is closed, for the next. */
async function timedOpen(page: Page): Promise<{ ms: number; transport: string }> {
  // Home lists the targets again after each Close.
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  // The link by its locator; the status is made with the session view, after the click, in the
  // app's root (no shadow root): the observer watches the app.
  const ms = await page.getByTestId('salsa-target-dev-ssh').evaluate(
    (target: HTMLElement) =>
      new Promise<number>((resolve, reject) => {
        const app = document.getElementById('app');
        if (app === null) {
          reject(new Error('the page has no app'));
          return;
        }
        const status = () => app.querySelector('[data-testid="app-session-status"]');
        const start = performance.now();
        const timer = setTimeout(() => {
          observer.disconnect();
          reject(new Error(`dev-ssh wasn't open within 10 s: ${status()?.textContent}`));
        }, 10_000);
        const observer = new MutationObserver(() => {
          if (status()?.textContent !== 'Open') return;
          observer.disconnect();
          clearTimeout(timer);
          resolve(performance.now() - start);
        });
        observer.observe(app, { childList: true, characterData: true, subtree: true });
        target.click();
      }),
  );
  const net = await hookOf(page).net();
  expect(net?.status).toBe('connected');
  // As the old page's status bar said it.
  const transport = `transport: ${net?.transport ?? '–'}`;
  await closeShown(page);
  return { ms, transport };
}

/** Where the app keeps what it learnt of WebTransport to each edge (transport-memory.ts). */
const MEMORY_KEY = 'salsa.transport.webtransport-lost';

/** `count` opens on the page at `url`, one after another; with `forget`, each with nothing
 * remembered of WebTransport. */
async function opens(page: Page, url: string, count: number, forget = false): Promise<{ ms: number; transport: string }[]> {
  await page.goto(url);
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  const out = [];
  for (let i = 0; i < count; i++) {
    if (forget) await page.evaluate((key) => localStorage.removeItem(key), MEMORY_KEY);
    out.push(await timedOpen(page));
  }
  return out;
}

test("the race's choice, the fallback's cost and a terminal's open over each transport @transport-perf", async ({ page }) => {
  test.setTimeout(180_000);
  const raced = await opens(page, appUrl(), RACED);
  const wss = await opens(page, appUrl('?transport=wss'), FORCED);
  const webtransport = await opens(page, appUrl('?transport=webtransport'), FORCED);
  const fallback = await opens(page, appUrl('', blackholeUrl()), FORCED, true);
  // The last fallback's loss is remembered: these go over WSS without the race.
  const remembered = await opens(page, appUrl('', blackholeUrl()), FORCED);

  // What a forced transport is, and where a dropped UDP path ends.
  expect(new Set(wss.map((o) => o.transport))).toEqual(new Set(['transport: wss']));
  expect(new Set(webtransport.map((o) => o.transport))).toEqual(new Set(['transport: webtransport']));
  expect(new Set(fallback.map((o) => o.transport))).toEqual(new Set(['transport: wss']));
  expect(new Set(remembered.map((o) => o.transport))).toEqual(new Set(['transport: wss']));
  for (const o of raced) expect(o.transport).toMatch(/^transport: (webtransport|wss)$/);

  const ms = (samples: { ms: number }[]) => summary(samples.map((o) => o.ms));
  const report = {
    race: { n: raced.length, webtransport: raced.filter((o) => o.transport === 'transport: webtransport').length },
    open_ms: { wss: ms(wss), webtransport: ms(webtransport) },
    fallback_open_ms: ms(fallback),
    // What a network that drops UDP costs an open: the race's 250 ms, and little more.
    fallback_added_ms: Math.round((ms(fallback).p50 - ms(wss).p50) * 10) / 10,
    remembered_open_ms: ms(remembered),
    remembered_added_ms: Math.round((ms(remembered).p50 - ms(wss).p50) * 10) / 10,
  };
  const out = process.env['SALSA_TRANSPORT_PERF_OUT'];
  if (out) writeFileSync(out, `${JSON.stringify(report)}\n`);
});
