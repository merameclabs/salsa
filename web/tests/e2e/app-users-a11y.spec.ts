// Axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice
// rules find nothing on the people's screens, in either theme: first run's form with an error and its
// done state, and sign-in on that server before and after (first run's note, passkeys alone); sign-in
// with the identity provider; Preferences' passkeys with the remove dialog open; Users, an empty
// search, a user with errors and the stale alert, and Roles. The passkey list, the user's 400 and the
// 412 are the test's own answers (`page.route`), so nothing on the shared login server changes. As
// in app-a11y.spec.ts, axe's contexts bypass the CSP.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, idpSignIn, themed } from './app-helpers.ts';
import { type FirstRunServer, startFirstRun } from './first-run-helpers.ts';
import { addVirtualAuthenticator, loginUrl } from './helpers.ts';

let server: FirstRunServer | null = null;
test.afterEach(async () => {
  await server?.stop();
  server = null;
});

const THEMES = ['light', 'dark'] as const;

test('no axe violation in first run, sign-in, the passkeys section, users, a user and roles, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
  };

  // First run, open: the form with an error, and sign-in with first run's note.
  server = await startFirstRun();
  for (const theme of THEMES) {
    const page = await themed(browser, theme);
    await page.goto(`${server.url}/app/setup`);
    await page.getByTestId('app-first-run-code').fill('AAAA-AAAA-AAAA-AAAA-AAAA');
    await page.getByTestId('app-first-run-email').fill('not an email');
    await page.getByTestId('app-first-run-name').fill('Root');
    await page.getByTestId('app-first-run-submit').click();
    await expect(page.getByTestId('app-first-run-errors')).toBeFocused();
    await check(page, "first run's form with an error", theme);
    await page.goto(`${server.url}/app/sign-in`);
    await expect(page.getByTestId('app-sign-in-first-run')).toBeVisible();
    await check(page, 'sign-in while first run is open, without an identity provider', theme);
    await page.context().close();
  }
  // Completed: its done state, and sign-in with passkeys alone.
  const admin = await themed(browser, 'light');
  await addVirtualAuthenticator(admin);
  await admin.goto(server.link);
  await admin.getByTestId('app-first-run-email').fill('root@example.test');
  await admin.getByTestId('app-first-run-name').fill('Root');
  await admin.getByTestId('app-first-run-submit').click();
  await expect(admin.getByTestId('app-checklist')).toBeVisible();
  await check(admin, 'home with the checklist', 'light');
  await admin.context().close();
  for (const theme of THEMES) {
    const page = await themed(browser, theme);
    await page.goto(server.link);
    await expect(page.getByTestId('app-first-run-done')).toBeVisible();
    await check(page, "first run's done state", theme);
    await page.goto(`${server.url}/app/sign-in`);
    await expect(page.getByTestId('app-sign-in-passkey')).toBeVisible();
    await expect(page.getByTestId('app-sign-in-oidc')).toHaveCount(0);
    await check(page, 'sign-in without an identity provider', theme);
    await page.context().close();
  }

  for (const theme of THEMES) {
    // Sign-in with the identity provider; then frank, the login server's admin.
    const page = await themed(browser, theme);
    await page.goto(appUrl('sign-in', loginUrl()));
    await expect(page.getByTestId('app-sign-in-oidc')).toBeVisible();
    await check(page, 'sign-in with an identity provider', theme);
    await page.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(page, 'frank@example.test');
    await expect(page.getByTestId('app-user-menu')).toHaveText('frank@example.test');

    // Preferences' passkeys, with one passkey and its remove dialog open.
    await page.route(/\/api\/v1\/me\/passkeys(\?.*)?$/, (route) =>
      route.request().method() === 'GET'
        ? route.fulfill({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({
              items: [{ id: 'pk-0123456789abcdef01234567', created_at: '2026-11-23T10:00:00Z', last_used_at: null, etag: '"0123456789abcdef0123456789abcdef"' }],
              next_cursor: null,
            }),
          })
        : route.continue(),
    );
    await page.goto(appUrl('preferences', loginUrl()));
    await expect(page.getByTestId('app-passkeys-list')).toBeVisible();
    await check(page, "Preferences' passkeys", theme);
    await page.getByTestId('app-passkey-remove-pk-0123456789abcdef01234567').click();
    await expect(page.getByTestId('app-passkey-remove-dialog')).toBeVisible();
    await check(page, 'the passkey remove dialog', theme);
    await page.getByTestId('app-passkey-remove-cancel').click();

    // Users, an empty search, and Roles.
    await page.goto(appUrl('admin/users', loginUrl()));
    await expect(page.getByTestId('app-admin-users-table')).toBeVisible();
    await check(page, 'Users', theme);
    await page.goto(appUrl('admin/users?q=nothing-like-it', loginUrl()));
    await expect(page.getByTestId('app-admin-users-empty')).toBeVisible();
    await check(page, 'an empty search', theme);
    await page.goto(appUrl('admin/roles', loginUrl()));
    await expect(page.getByTestId('app-admin-roles-table')).toBeVisible();
    await check(page, 'Roles', theme);

    // frank's own page: with errors (the test's 400), then the stale alert (the test's 412). The
    // server is never asked to change him.
    await page.goto(appUrl('admin/users', loginUrl()));
    await page.getByTestId('app-admin-users-search').fill('frank');
    await page.getByTestId('app-admin-users-table').getByRole('link', { name: 'frank' }).click();
    await expect(page.getByTestId('app-admin-user-form')).toBeVisible();
    await check(page, 'a user', theme);
    let answer: { status: number; body: object } = {
      status: 400,
      body: {
        type: 'about:blank', title: 'Bad Request', status: 400, code: 'invalid_request', detail: 'the request is invalid', retryable: false,
        errors: [{ in: 'body', name: '/roles/0', detail: 'a role name is 1 to 63 lowercase letters, digits or dashes' }],
      },
    };
    await page.route(/\/api\/v1\/admin\/users\/u-[0-9a-f]{24}$/, (route) =>
      route.request().method() === 'PUT'
        ? route.fulfill({ status: answer.status, contentType: 'application/problem+json', body: JSON.stringify(answer.body) })
        : route.continue(),
    );
    await page.getByTestId('app-admin-user-roles').fill('Not A Role');
    await page.getByTestId('app-admin-user-save').click();
    await expect(page.getByTestId('app-admin-user-errors')).toBeFocused();
    await check(page, 'a user with errors', theme);
    answer = {
      status: 412,
      body: { type: 'about:blank', title: 'Precondition Failed', status: 412, code: 'stale', detail: 'the user changed', retryable: false },
    };
    await page.getByTestId('app-admin-user-save').click();
    await expect(page.getByTestId('app-admin-user-stale')).toBeVisible();
    await check(page, 'the stale alert', theme);
    await page.context().close();
  }
  expect(found).toEqual([]);
});
