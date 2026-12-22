// The runs view: axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its
// best-practice rules find nothing on it, in either theme, on the --dev server: with no run, and
// with a run in each list (one waiting for a confirmation, one at work, one ended) and the form's
// errors shown. As in app-a11y.spec.ts, axe's context bypasses the CSP. The page sees only
// this test's runs, sessions, confirmations and providers, so that it checks what it made.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, axeViolations, appUrl, themed, chooseTarget } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';

const THEMES = ['light', 'dark'] as const;

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
test.afterEach(async () => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  desktops = [];
  vendors = [];
});

test('no axe violation on the runs view, empty and with a run in each list, in either theme @app', async ({ browser }) => {
  test.setTimeout(240_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    for (const v of await axeViolations(p)) found.push(`${theme} ${what}: ${v}`);
  };
  for (const theme of THEMES) {
    const page = await themed(browser, theme);
    const names: string[] = [];
    const targets: string[] = [];
    try {
      // A run that waits for a confirmation (prod), one whose model thinks, one done at once.
      for (const [k, holds] of [[], ['0:/nonexistent/never'], []].entries()) {
        const vendor = await startVendor(undefined, holds);
        vendors.push(vendor);
        const name = providerName();
        names.push(name);
        await setUpProvider(page, name, vendor);
        const desk = await desktopFor(env('SALSA_E2E_STATE'), [], k === 0 ? ['--tag', 'prod'] : []);
        desktops.push(desk);
        targets.push(desk.target);
      }
      await onlyRunsOn(page, new Set(targets), new Set(names));
      await page.goto(appUrl('runs'));
      await expect(page.getByTestId('app-runs-empty')).toBeVisible();
      await expect(page.getByTestId('app-runs-new-target')).toBeVisible();
      await check(page, 'the runs view, empty', theme);

      // The form's errors.
      await page.getByTestId('app-runs-new-start').click();
      await expect(page.getByTestId('app-runs-new').locator('.ds-error')).toHaveText(['Choose the target it works on.', 'Say what the agent should do.']);
      await expect(page.getByTestId('app-runs-new-target')).toBeFocused();
      await check(page, "the runs view's form with errors", theme);

      for (const [k, target] of targets.entries()) {
        await chooseTarget(page, 'app-runs-new-target', target);
        await page.getByTestId('app-runs-new-provider').selectOption(names[k] ?? '');
        await page.getByTestId('app-runs-new-task').fill('Type salsa in the window');
        await page.getByTestId('app-runs-new-start').click();
        await expect(page.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
      }
      await expect(page.getByTestId('app-runs-needs').getByTestId('app-runs-run')).toHaveCount(1, { timeout: 30_000 });
      await expect(page.getByTestId('app-runs-running').getByTestId('app-runs-run')).toHaveCount(1, { timeout: 30_000 });
      await expect(page.getByTestId('app-runs-ended').getByTestId('app-runs-run')).toHaveCount(1, { timeout: 30_000 });
      await check(page, 'the runs view, a run in each list', theme);
    } finally {
      // The runs still going are stopped, and the providers removed.
      await stopRunsOn(page, new Set(targets));
      for (const name of names) await removeProvider(page, name);
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});
