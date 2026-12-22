// Axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice
// rules find nothing on the admin's routes and dialogs, in either theme: the list, the empty list,
// a new target with each kind chosen, a config target's edit, a form with errors, the stale
// alert, the forbidden state (alice, on the login server), and the delete and secret dialogs open.
// As in app-a11y.spec.ts, axe's contexts bypass the CSP.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, idpSignIn, themed } from './app-helpers.ts';
import { cleanUp, fill } from './app-admin-helpers.ts';
import { addTarget, env, salsaCli, uniqueName } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

let made: string | null = null;
test.afterEach(() => {
  if (made !== null) cleanUp(env('SALSA_E2E_STATE'), [made]);
  made = null;
});

test("no axe violation on the admin's routes and dialogs, in either theme @app", async ({ browser }) => {
  test.setTimeout(150_000);
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('adm-axe');
  made = name;
  addTarget(state, name, 5999, ['--password-ref', `${name}-pw`]);
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    await page.goto(appUrl('admin/targets'));
    await expect(page.getByTestId('app-admin-table')).toBeVisible();
    await check(page, 'the list', theme);
    await page.getByTestId(`app-admin-actions-${name}`).click();
    await check(page, 'the row menu', theme);
    await page.getByTestId(`app-admin-delete-${name}`).click();
    await expect(page.getByTestId('app-admin-delete-dialog')).toBeVisible();
    await check(page, 'the delete dialog', theme);
    await page.getByTestId('app-admin-delete-cancel').click();
    await page.goto(appUrl('admin/targets?q=nothing-like-it'));
    await expect(page.getByTestId('app-admin-empty')).toBeVisible();
    await check(page, 'the empty list', theme);

    for (const kind of ['ssh', 'vnc', 'rdp'] as const) {
      await page.goto(appUrl('admin/targets/new'));
      await page.getByTestId(`admin-field-kind-${kind}`).check();
      await check(page, `new, ${kind}`, theme);
    }
    // The websocket address and a header, the host CA, a KDC: the rest of the alternatives.
    await page.getByTestId('admin-field-kind-ssh').check();
    await page.getByTestId('admin-field-address.type-websocket').check();
    await page.getByTestId('admin-field-address.headers-add').click();
    await page.getByTestId('admin-field-host_trust.type-ca').check();
    await check(page, 'new, ssh over websocket with a header and a host CA', theme);
    await page.getByTestId('admin-secret-new-password_ref').click();
    await expect(page.getByTestId('app-admin-secret-dialog')).toBeVisible();
    await check(page, 'the secret dialog', theme);
    await page.getByTestId('app-admin-secret-cancel').click();

    // A form with errors.
    await page.goto(appUrl('admin/targets/new'));
    await fill(page, 'name', 'axe-errors');
    await fill(page, 'address.port', '70000');
    await page.getByTestId('app-admin-save').click();
    await expect(page.getByTestId('app-admin-errors')).toBeFocused();
    await check(page, 'a form with errors', theme);

    // A config target's edit, read-only.
    await page.goto(appUrl('admin/targets/dev-ssh'));
    await expect(page.getByTestId('app-admin-read-only')).toBeVisible();
    await check(page, "a config target's edit", theme);

    // The stale alert: the target changed through the CLI after the page loaded.
    await page.goto(appUrl(`admin/targets/${name}`));
    await expect(page.getByTestId('admin-field-password_ref')).toHaveValue(`${name}-pw`);
    await check(page, 'an edit', theme);
    const port = theme === 'light' ? '5997' : '5996';
    expect(salsaCli(['target', 'add', name, '--kind', 'vnc', '--host', '127.0.0.1', '--port', port, '--password-ref', `${name}-pw`, '--replace'], state).status).toBe(0);
    await page.getByTestId('app-admin-save').click();
    await expect(page.getByTestId('app-admin-stale')).toBeVisible();
    await check(page, 'the stale alert', theme);
    await page.context().close();

    // The forbidden state: alice isn't an admin of the login server.
    const alice = await themed(browser, theme);
    await alice.goto(appUrl('admin/targets', loginUrl()));
    await alice.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(alice, 'alice@example.test');
    await expect(alice.getByTestId('app-forbidden')).toBeVisible();
    await check(alice, 'the forbidden state', theme);
    await alice.context().close();
  }
  expect(found).toEqual([]);
});
