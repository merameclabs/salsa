// Live sessions and the audit log: axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice rules find
// nothing on the live sessions and the audit log, in either theme, on the `--dev` server (whose
// browser is an admin): the live list with a terminal and a desktop in it, their thumbnails shown,
// as cards and as a table, at a laptop's size and a tablet's,
// and its End dialog open, the empty
// state's words through the test's own answer, and the audit log with its filters, To before From,
// and none matching. As in app-a11y.spec.ts, axe's contexts bypass the CSP.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, sessionOpen, themed } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

let desktop: Desktop | null = null;
test.afterEach(async () => {
  await desktop?.done();
  desktop = null;
});

const THEMES = ['light', 'dark'] as const;
const SIZES = [
  { width: 1280, height: 800 },
  { width: 768, height: 1024 },
] as const;

test('no axe violation in the live sessions and the audit log, in either theme @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const found: string[] = [];
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const check = async (p: Page, what: string, theme: Theme) => {
    await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(p)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of THEMES) {
    const p = await themed(browser, theme);
    // A session of the page's own, so that the list has a row with Watch and End.
    await p.goto(appUrl('targets/dev-ssh'));
    await sessionOpen(p);
    // A desktop beside it, so that the list shows both kinds of thumbnail.
    const d = await p.context().newPage();
    await d.goto(appUrl(`targets/${desktop.target}`));
    await sessionOpen(d);
    await p.getByTestId('app-nav-live').click();
    for (const size of SIZES) {
      await p.setViewportSize(size);
      for (const shown of ['grid', 'table'] as const) {
        await p.getByTestId(`app-live-view-${shown}`).check();
        await expect(p.getByTestId(`app-live-${shown}`)).toBeVisible({ timeout: 10_000 });
        await expect(p.getByTestId('app-live-thumb-text').first()).toBeVisible({ timeout: 10_000 });
        await expect(p.getByTestId('app-live-thumb-image').first()).toBeVisible({ timeout: 10_000 });
        await check(p, `Live sessions as ${shown} at ${size.width}`, theme);
      }
    }
    await p.getByTestId('app-live-view-grid').check();
    await p.getByTestId('app-live-end').first().click();
    await expect(p.getByTestId('app-live-end-dialog')).toBeVisible();
    await check(p, 'Live sessions, the End dialog', theme);
    await p.getByTestId('app-live-end-cancel').click();
    await d.close();
    // No session live: the test's own answer.
    await p.route('**/api/v1/live-sessions?**', (route) =>
      route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ items: [], next_cursor: null, total: 0 }) }),
    );
    await p.goto(appUrl('live'));
    await expect(p.getByTestId('app-live-empty')).toHaveText('No session is live.');
    await check(p, 'Live sessions, none', theme);
    await p.unroute('**/api/v1/live-sessions?**');
    // The audit log, with entries (at both sizes); To before From; none matching.
    await p.goto(appUrl('audit?action=session.'));
    await expect(p.getByTestId('app-audit-table')).toBeVisible();
    for (const size of SIZES) {
      await p.setViewportSize(size);
      await check(p, `Audit log at ${size.width}`, theme);
    }
    await p.goto(appUrl('audit?from=2026-11-24&to=2026-11-22'));
    await expect(p.getByTestId('app-audit-to-error')).toBeVisible();
    await check(p, 'Audit log, To before From', theme);
    await p.goto(appUrl('audit?action=no.such.action'));
    await expect(p.getByTestId('app-audit-empty')).toBeVisible();
    await check(p, 'Audit log, none matching', theme);
    await p.context().close();
  }
  expect(found).toEqual([]);
});
