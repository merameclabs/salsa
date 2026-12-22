// Agents in the app (Agents in the app): axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice
// rules find nothing on the LLM providers page (its list, and its dialog with an error) and on the
// agent panel beside a desktop (its form, then a run waiting for a confirmation), in either theme,
// on the --dev server. As in app-a11y.spec.ts, axe's context bypasses the CSP.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, openFromHome, panel, themed } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor } from './app-runs-helpers.ts';

const THEMES = ['light', 'dark'] as const;

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
test.afterEach(async () => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  desktops = [];
  vendors = [];
});

test('no axe violation on the providers page and the agent panel, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    for (const v of await axeViolations(p)) found.push(`${theme} ${what}: ${v}`);
  };
  for (const theme of THEMES) {
    const page = await themed(browser, theme);
    const vendor = await startVendor();
    vendors.push(vendor);
    const name = providerName();
    await setUpProvider(page, name, vendor);
    try {
      await page.goto(appUrl('admin/providers'));
      await expect(page.getByTestId(`app-providers-name-${name}`)).toBeVisible();
      await check(page, 'the providers', theme);
      await page.getByTestId('app-providers-add').click();
      await page.getByTestId('app-providers-save').click();
      await expect(page.getByTestId('app-providers-edit-dialog').getByRole('alert').first()).toBeVisible();
      await check(page, 'the provider dialog with errors', theme);
      await page.getByTestId('app-providers-cancel').click();

      const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
      desktops.push(desk);
      await page.goto(appUrl());
      await openFromHome(page, desk.target);
      const p = panel(page, desk.target);
      await p.getByTestId('app-session-agent').click();
      const agent = p.getByTestId('app-agent-panel');
      await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
      await check(page, 'the agent panel', theme);
      const select = agent.getByTestId('salsa-agent-provider');
      if (await select.count()) await select.selectOption(name);
      await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
      await agent.getByTestId('salsa-agent-start').click();
      await expect(agent.getByTestId('salsa-agent-confirm')).toBeVisible({ timeout: 30_000 });
      await check(page, 'a run waiting for a confirmation', theme);
      await agent.getByTestId('salsa-agent-stop').click();
      await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 5_000 });
    } finally {
      await removeProvider(page, name);
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});
