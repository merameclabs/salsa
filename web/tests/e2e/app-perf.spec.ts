// The app's performance (`measure app`): on the e2e `--dev` server,
// - home's first list: from a navigation to /app/ to the app's `salsa-app-home` mark, which home
//   sets when its first list renders;
// - a terminal's first picture: from performance.now() just before a click on dev-ssh's link at
//   home to the element's `salsa-ready`, each from a new navigation to home.
// With SALSA_APP_PERF_OUT it makes 22 of each, leaves the first two out, and writes
// {"home_ready_ms", "ssh_open_ms", "samples"}; without it, it makes three of each and checks that
// each completes. checks/53-the-app-shell-design-system/app-perf.sh runs it alone, with every CPU kept awake.

import { writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { summary } from './desktop-helpers.ts';

const OUT = process.env['SALSA_APP_PERF_OUT'] ?? '';
const RUNS = OUT === '' ? 3 : 22;
const WARM = OUT === '' ? 0 : 2;

/** A navigation to home: ms from its start to the `salsa-app-home` mark. */
async function homeReady(page: Page): Promise<number> {
  await page.goto(appUrl());
  const handle = await page.waitForFunction(
    () => performance.getEntriesByName('salsa-app-home', 'mark')[0]?.startTime ?? null,
    null,
    { timeout: 10_000 },
  );
  const ms = (await handle.jsonValue()) as number;
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  return ms;
}

/** From home, a click on dev-ssh: ms from just before it to the element's salsa-ready. */
async function sshOpen(page: Page): Promise<number> {
  await page.goto(appUrl());
  const link = page.getByTestId('salsa-target-dev-ssh');
  await expect(link).toBeVisible();
  const ms = await link.evaluate(
    (a) =>
      new Promise<number>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('no salsa-ready within 15 s')), 15_000);
        document.addEventListener(
          'salsa-ready',
          () => {
            clearTimeout(timer);
            resolve(performance.now() - start);
          },
          { once: true },
        );
        const start = performance.now();
        (a as HTMLAnchorElement).click();
      }),
  );
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  return ms;
}

test("the app's home and a terminal's first picture, from navigation and from a click @app-perf", async ({ page }) => {
  test.setTimeout(300_000);
  const home: number[] = [];
  const ssh: number[] = [];
  for (let i = 0; i < RUNS; i += 1) {
    const ms = await homeReady(page);
    if (i >= WARM) home.push(ms);
  }
  for (let i = 0; i < RUNS; i += 1) {
    const ms = await sshOpen(page);
    if (i >= WARM) ssh.push(ms);
  }
  expect(home).toHaveLength(RUNS - WARM);
  expect(ssh).toHaveLength(RUNS - WARM);
  for (const ms of [...home, ...ssh]) expect(ms).toBeGreaterThan(0);
  if (OUT !== '') {
    writeFileSync(OUT, JSON.stringify({ home_ready_ms: summary(home), ssh_open_ms: summary(ssh), samples: home.length + ssh.length }));
  }
});
