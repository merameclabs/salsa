// The workspace's accessibility (WCAG 2.2 AA, as the gate tests it): axe-core's WCAG 2.0, 2.1
// and 2.2 A and AA rules and its best-practice rules find nothing in the workspace, in either theme:
// two tabs, the Session menu open (a terminal's, and a desktop's with its Zoom),
// the details open, a toast, the prompt dialog, the full
// workspace's note, and the preferences with an error and with the stale alert. axe's own code uses
// DOM sinks the CSP forbids, so its contexts bypass the CSP (as in app-a11y.spec.ts).
//
// The preferences' error and stale answers are the server's shapes, fulfilled by the test, so no
// preference of `--dev`'s shared user changes.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, panel, panelDrawn, panelOpen, themed } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Navigates in place, as a link does (the workspace keeps its tabs). */
async function goInPlace(page: Page, url: string): Promise<void> {
  await page.evaluate((u) => {
    history.pushState(null, '', u);
    dispatchEvent(new PopStateEvent('popstate'));
  }, url);
}

/** A problem details answer. */
function problem(status: number, code: string, errors: object[] | null = null): { status: number; contentType: string; body: string } {
  return {
    status,
    contentType: 'application/problem+json',
    body: JSON.stringify({ type: 'about:blank', title: code, status, code, detail: code, retryable: false, ...(errors === null ? {} : { errors }) }),
  };
}

test('no axe violation in the workspace, its menu, details, dialogs and toasts, or the preferences, in either theme @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
  };
  const auth = env('SALSA_AUTH_URL');
  desktop = await desktopFor(env('SALSA_E2E_STATE'));

  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    // Two tabs: dev-ssh, and a join of its session (a second window's, here the same page's).
    await page.goto(appUrl('targets/dev-ssh'));
    const ssh = panel(page, 'dev-ssh');
    await panelOpen(ssh);
    const id = await ssh.locator('salsa-terminal').evaluate((e) => (e as unknown as { status: { session: string } }).status.session);
    await goInPlace(page, `/app/sessions/${id}?kind=terminal`);
    await panelOpen(panel(page, `join.${id}`));
    await page.getByTestId('app-tab-dev-ssh').click();
    await expect(ssh).toBeVisible();
    await check(page, 'two tabs', theme);

    // The Session menu open; then the details open; then a toast (the join link's).
    await ssh.getByTestId('app-session-menu').click();
    await expect(ssh.getByTestId('app-session-menu-list')).toBeVisible();
    await check(page, 'the Session menu, open', theme);
    await ssh.getByTestId('app-session-details').click();
    await expect(ssh.getByTestId('app-session-details-panel')).toBeVisible();
    await check(page, 'the details, open', theme);
    await ssh.getByTestId('app-session-menu').click();
    await ssh.getByTestId('app-session-menu-copy-link').click();
    await expect(ssh.locator('[data-testid="app-toast"][data-kind="link"]')).toBeVisible();
    await page.mouse.move(5, 5);
    await check(page, 'a toast', theme);

    // The full workspace: eight tabs (joins of sessions that don't exist fail, and keep their
    // tabs), then a ninth target's note.
    for (let k = 0; k < 6; k += 1) await goInPlace(page, `/app/sessions/none-${k}?kind=terminal`);
    await expect(page.getByTestId('app-tabs').getByRole('tab')).toHaveCount(8);
    await goInPlace(page, '/app/targets/dev-ssh-badpin');
    await expect(page.getByTestId('app-workspace-full')).toHaveText('You have 8 sessions open. Close one to open dev-ssh-badpin.');
    await check(page, 'the full note', theme);

    // The preferences: a 400 with its field's error, then a 412's stale alert.
    await goInPlace(page, '/app/preferences');
    await expect(page.getByTestId('app-prefs-form')).toBeVisible();
    await check(page, 'the preferences', theme);
    let answer = problem(400, 'invalid_request', [{ in: 'body', name: '/keyboard_layout', detail: 'must be one of the layouts' }]);
    await page.route('**/api/v1/me/preferences', (route) => (route.request().method() === 'PUT' ? route.fulfill(answer) : route.continue()));
    await page.getByTestId('app-prefs-save').click();
    await expect(page.getByTestId('app-prefs-errors')).toBeVisible();
    await expect(page.getByTestId('app-prefs-layout')).toHaveAttribute('aria-invalid', 'true');
    await check(page, 'the preferences with an error', theme);
    answer = problem(412, 'stale');
    await page.getByTestId('app-prefs-save').click();
    await expect(page.getByTestId('app-prefs-stale')).toBeVisible();
    await check(page, 'the preferences, stale', theme);
    await page.context().close();

    // The prompt dialog, on the auth server's kbd-otp.
    const prompted = await themed(browser, theme);
    await prompted.goto(`${auth}/app/targets/kbd-otp`);
    await expect(prompted.getByTestId('app-prompt-dialog')).toBeVisible({ timeout: 15_000 });
    await check(prompted, 'the prompt dialog', theme);
    await prompted.context().close();

    // A desktop's Session menu, open: its keys, Paste, the join link, and the Zoom group.
    const shown = await themed(browser, theme);
    await shown.goto(appUrl(`targets/${desktop.target}`));
    const d = panel(shown, desktop.target);
    await panelOpen(d, 30_000);
    await panelDrawn(d);
    await d.getByTestId('app-session-menu').click();
    await expect(d.getByTestId('app-session-menu-zoom-fit')).toHaveAttribute('aria-checked', 'true');
    await expect(d.getByTestId('app-session-menu-zoom-100')).toBeVisible();
    await check(shown, "a desktop's Session menu, open", theme);
    await shown.context().close();
  }
  expect(found).toEqual([]);
});
