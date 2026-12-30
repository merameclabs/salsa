// The inbox and a confirmation: axe-core's WCAG 2.0, 2.1 and 2.2 A
// and AA rules and its best-practice rules find nothing on the inbox with a held desktop act (its
// screen, marker and the agent's words) and an agent's live session, on a confirmation's own page
// pending and declined, and on the page of one that isn't there, in either theme, on the --dev
// server; and each of their controls has a test id. As in app-a11y.spec.ts, axe's context bypasses the CSP.

import { expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, themed, withoutTestId } from './app-helpers.ts';
import { card, heldOf } from './app-inbox-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

const THEMES = ['light', 'dark'] as const;

let desktops: Desktop[] = [];
test.afterEach(async () => {
  await Promise.all(desktops.map((d) => d.done()));
  desktops = [];
});

test('no axe violation on the inbox or a confirmation, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const check = async (what: string, theme: Theme, page: import('@playwright/test').Page) => {
    for (const v of await axeViolations(page)) found.push(`${theme} ${what}: ${v}`);
    for (const c of await withoutTestId(page)) found.push(`${theme} ${what}: no test id: ${c}`);
  };
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  for (const theme of THEMES) {
    const page = await themed(browser, theme);
    const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `inbox-a11y-${theme}-${Date.now()}` });
    const handle = opened.sc['handle'] as string;
    try {
      const act = { handle, return: 'none', actions: [{ type: 'click', x: 120, y: 80 }], justification: 'Open the <i>settings</i>' };
      const held = heldOf(await devMcp(page, 'act', act));
      await page.goto(appUrl('inbox'));
      const c = card(page, held.id);
      await expect(c).toBeVisible({ timeout: 10_000 });
      await expect.poll(() => c.getByTestId('app-confirm-screen-image').evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
      await expect(page.getByTestId(`app-inbox-session-${handle}`)).toBeVisible({ timeout: 10_000 });
      await check('the inbox with a held act and a session', theme, page);

      await page.goto(held.url);
      await expect(page.getByTestId('app-confirm-state')).toHaveText('It waits for you.');
      await expect.poll(() => c.getByTestId('app-confirm-screen-image').evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
      await check('a pending confirmation', theme, page);
      await c.getByTestId('app-confirm-no').click();
      await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.');
      await check('a declined confirmation', theme, page);

      await page.goto(appUrl('confirmations/ap-000000000000000000000000'));
      await expect(page.getByTestId('app-confirm-gone')).toBeVisible();
      await check('a confirmation that is not there', theme, page);
    } finally {
      await devMcp(page, 'session_close', { handle }).catch(() => {});
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});
