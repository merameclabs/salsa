// `measure embed`: an embedded session's first picture, from connect():
// 22 connects of the plain example's terminal on dev-ssh and 22 of its desktop on one 1024x768 vnc
// testenv, each closed before the next, timed from performance.now() just before connect() to the
// element's salsa-ready; the first two of each are left out. With SALSA_EMBED_PERF_OUT it writes
// {"ssh_ready_ms", "vnc_ready_ms", "samples"}; without it, it checks that each connect got ready.

import { writeFileSync } from 'node:fs';
import { type Page, expect, test } from '@playwright/test';
import { type Desktop, desktopFor, env, summary } from './desktop-helpers.ts';

const RUNS = 22;
const WARM = 2;

/** One connect of `testid`: ms from just before connect() to salsa-ready, then closed. */
async function timedConnect(page: Page, testid: string): Promise<number> {
  return page.getByTestId(testid).evaluate(
    (e: any) =>
      new Promise<number>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('no salsa-ready within 15 s')), 15_000);
        const ready = () => {
          const ms = performance.now() - start;
          clearTimeout(timer);
          e.removeEventListener('salsa-ready', ready);
          resolve(ms);
        };
        e.addEventListener('salsa-ready', ready);
        const start = performance.now();
        e.connect();
      }),
  );
}

async function closed(page: Page, testid: string): Promise<void> {
  await page.getByTestId(testid).evaluate((e: any) => e.close());
  await expect.poll(() => page.getByTestId(testid).evaluate((e: any) => e.status.status), { timeout: 10_000 }).toBe('closed');
}

test.use({ viewport: { width: 1400, height: 1700 } });

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test("embedded terminals' and desktops' first picture, from connect @embed-perf", async ({ page }) => {
  test.setTimeout(300_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--size', '1024x768']);
  await page.goto(`${env('SALSA_EMBED_HOST_URL')}?terminal=dev-ssh&desktop=${encodeURIComponent(desktop.target)}`);
  const ssh: number[] = [];
  const vnc: number[] = [];
  for (let i = 0; i < RUNS; i++) {
    const ms = await timedConnect(page, 'host-terminal');
    await closed(page, 'host-terminal');
    if (i >= WARM) ssh.push(ms);
  }
  for (let i = 0; i < RUNS; i++) {
    const ms = await timedConnect(page, 'host-desktop');
    await closed(page, 'host-desktop');
    if (i >= WARM) vnc.push(ms);
  }
  expect(ssh).toHaveLength(RUNS - WARM);
  expect(vnc).toHaveLength(RUNS - WARM);
  const out = process.env['SALSA_EMBED_PERF_OUT'];
  if (out !== undefined && out !== '') {
    writeFileSync(out, JSON.stringify({ ssh_ready_ms: summary(ssh), vnc_ready_ms: summary(vnc), samples: ssh.length + vnc.length }));
  }
});
