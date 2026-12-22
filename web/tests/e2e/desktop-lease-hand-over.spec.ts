import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { clickXterm, desktopDrawn, devStats, egressShown, pixelsEqualXwd, psnrAtLeast } from './desktop-app-helpers.ts';
import { type Vnc, env, fileHolds, rdpDesktopFor, rest, typeKeys } from './desktop-helpers.ts';

// On an agent's rdp desktop a lease hand-over is a V →
// passthrough transition (display-and-media.md §7.3). A watcher's page asks for passthrough, and
// the gateway serves it V on the watch rung. The person who takes the desktop over is its full
// primary: on the native rung, and on passthrough from the hand-over's Epoch, which the gateway
// forces where the target's stored readiness says its host resets in-channel (the testenv's
// `--gfx-reset` shadow server, probed). The one who held it before, or who hands it back, is a
// watcher on V again.

const VIEWPORT = { width: 1400, height: 1300 };
test.use({ viewport: VIEWPORT });

/** Each attached slot's egress and rung, in the order the gateway made them. */
async function slots(page: Page): Promise<string[]> {
  const listed = (await devStats(page))['video']['slots'] as { egress: string; rung: string | null }[];
  return listed.map((s) => `${s.egress}/${s.rung ?? '-'}`);
}

/** Types `word` into the testenv's xterm from `page`, into file `name`.txt, and waits for it. */
async function typed(page: Page, vnc: Vnc, name: string, word: string): Promise<void> {
  await clickXterm(page);
  await typeKeys(page, `echo ${word} > ${name}.txt`);
  await page.keyboard.press('Enter');
  await fileHolds(vnc, `${name}.txt`, word, 5000);
}

test("whoever takes over an agent's rdp desktop comes to passthrough, and the one before is a watcher on V again", async ({ page, browser }) => {
  test.setTimeout(180_000);
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--gfx-reset'], { probe: [] });
  const other = await browser.newContext({ ignoreHTTPSErrors: true, viewport: VIEWPORT });
  try {
    const opened = await rest(page, 'POST', '/sessions', { target: d.target, open_key: `hand-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;

    // Two watchers, this page and another browser's: V on the watch rung, though they asked for
    // passthrough.
    const url = appUrl(`sessions/${encodeURIComponent(handle)}?kind=desktop`);
    const viewer = await other.newPage();
    for (const p of [page, viewer]) {
      await p.goto(url);
      await desktopDrawn(p);
      await egressShown(p, 'v');
    }
    expect(await slots(page)).toEqual(['v/watch', 'v/watch']);

    // This page takes over: the native rung, then passthrough at the hand-over's Epoch.
    await page.getByTestId('app-lease-take-over').click();
    await expect(page.getByTestId('app-lease-state')).toHaveText('You are in control.');
    await egressShown(page, 'passthrough', 30_000);
    expect(await slots(page)).toEqual(['passthrough/-', 'v/watch']);
    expect((await devStats(page))['video']['epochs']['forced']).toBe(1);
    await typed(page, d.vnc, 'first', 'first-holder');
    await pixelsEqualXwd(page, d.vnc);

    // The other takes it from this one, within the forced Epochs' ten minutes: passthrough for
    // them, and this page is a watcher on V again.
    await viewer.getByTestId('app-lease-take-over').click();
    await expect(viewer.getByTestId('app-lease-state')).toHaveText('You are in control.');
    await egressShown(viewer, 'passthrough', 30_000);
    await egressShown(page, 'v');
    await expect(page.getByTestId('app-lease-take-over')).toBeVisible();
    expect(await slots(page)).toEqual(['v/watch', 'passthrough/-']);
    expect((await devStats(page))['video']['epochs']['forced']).toBe(2);
    await typed(viewer, d.vnc, 'second', 'second-holder');
    await pixelsEqualXwd(viewer, d.vnc);

    // Handed back: both watch over V, and the agent acts again.
    await viewer.getByTestId('app-lease-hand-back').click();
    await expect(viewer.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await egressShown(viewer, 'v');
    expect(await slots(page)).toEqual(['v/watch', 'v/watch']);
    const acted = await rest(page, 'POST', `/sessions/${handle}/act`, {
      space: 'screen',
      return: 'none',
      actions: [
        { type: 'click', x: 200, y: 100 },
        { type: 'type', text: 'echo agent-again > a.txt\n' },
      ],
    });
    expect(acted.status).toBe(200);
    await fileHolds(d.vnc, 'a.txt', 'agent-again', 10_000);
    // Over V (lossy), the screen as it is now.
    await psnrAtLeast(viewer, d.vnc, 40, 15_000);
    expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  } finally {
    await other.close();
    await d.done();
  }
});
