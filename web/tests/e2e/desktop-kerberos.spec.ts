import { expect, test } from '@playwright/test';

import { appUrl, hookOf } from './app-helpers.ts';
import { desktopDrawn, devStats, openDesktop } from './desktop-app-helpers.ts';
import { type KerberosDesktop, env, kerberosDesktopFor } from './desktop-helpers.ts';

// Kerberos-first RDP: the test realm (`salsa-dev testenv kdc`, MIT's KDC with a
// patch, and its KDC proxy) and an rdp testenv that accepts Kerberos (`testenv rdp
// --kerberos`). The server reaches the KDC through its dialer, by the KDC proxy. A vault target
// logs in as salsa@SALSA.TEST with Restricted Admin; a prompt target asks the person who opens it,
// in the sign-in dialog.

let desktop: KerberosDesktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a kerberos rdp target opens in the browser, and its login is kerberos', async ({
  page,
}) => {
  desktop = await kerberosDesktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  const stats = await devStats(page);
  expect(stats.login.mechanism).toBe('kerberos');
  expect(stats.login.logon).toBe('restricted-admin');
  expect(stats.login.account).toBe('salsa@SALSA.TEST');
  expect(stats.login.kdc_requests).toBeGreaterThanOrEqual(2);
});

test("a target that asks shows the sign-in dialog and opens with the person's own account", async ({
  page,
}) => {
  desktop = await kerberosDesktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl(`targets/${desktop.ask}`));
  const dialog = page.getByTestId('app-prompt-dialog');
  await expect(dialog).toBeVisible({ timeout: 15_000 });
  await expect(dialog).toHaveAccessibleName(`${desktop.ask} asks:`);
  await expect(dialog).toContainText('Your account for localhost (SALSA.TEST)');
  const inputs = dialog.locator('[data-testid^="app-prompt-input-"]');
  await expect(inputs).toHaveCount(2);
  await expect(inputs.nth(0)).toHaveAccessibleName('User');
  await expect(inputs.nth(1)).toHaveAccessibleName('Password');
  await expect(inputs.nth(0)).toHaveAttribute('type', 'text');
  await expect(inputs.nth(1)).toHaveAttribute('type', 'password');
  await inputs.nth(0).fill('alice');
  await inputs.nth(1).fill(desktop.alicePassword);
  await page.getByTestId('app-prompt-submit').click();
  await desktopDrawn(page);
  await expect(dialog).toBeHidden();
  const stats = await devStats(page);
  expect(stats.login.account).toBe('alice@SALSA.TEST');
  expect(stats.login.mechanism).toBe('kerberos');
  expect(stats.login.logon).toBe('delegate');
});

test('a wrong password at the sign-in dialog ends the open with auth_failed', async ({
  page,
}) => {
  desktop = await kerberosDesktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl(`targets/${desktop.ask}`));
  const dialog = page.getByTestId('app-prompt-dialog');
  const inputs = dialog.locator('[data-testid^="app-prompt-input-"]');
  await expect(inputs).toHaveCount(2, { timeout: 15_000 });
  await inputs.nth(0).fill('alice');
  await inputs.nth(1).fill(`not-${desktop.alicePassword}`);
  await page.getByTestId('app-prompt-submit').click();
  await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'auth_failed');
  expect((await hookOf(page).state())?.error).toBe('auth_failed');
  await expect(page.getByTestId('app-session-status')).toHaveText('Failed');
  await expect(dialog).toBeHidden();
});
