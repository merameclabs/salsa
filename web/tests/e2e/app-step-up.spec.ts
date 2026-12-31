// An admin's risky change needs a passkey used in the last 10 minutes (step-up).
// A login server of the test's own, with step-up on (the suite's shared one turns it off: its
// people sign in through the IdP), where frank holds admin and signs in through the test IdP, whose
// sign-in never counts. In Agents' policy he saves: the app asks him to confirm it's him; Cancel
// leaves the policy as it was and says why; with no passkey the dialog sends him to Preferences,
// where he adds one; back in the policy, Use your passkey saves it, and the next save asks nothing.

import { mkdirSync, rmSync } from 'node:fs';

import { expect, test } from '@playwright/test';

import { idpSignIn } from './app-helpers.ts';
import { ownLogin } from './app-own-login.ts';
import { addVirtualAuthenticator } from './helpers.ts';

test('an admin confirms a risky change with their passkey, which they add when they have none @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const base = test.info().outputPath('step-up');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  // No [admin] table: roles ["admin"], and step-up on, the defaults.
  const server = await ownLogin(base, { grants: [['frank@example.test', 'admin']] });
  try {
    const { url } = server;

    const context = await browser.newContext({ ignoreHTTPSErrors: true });
    const page = await context.newPage();
    await addVirtualAuthenticator(page);
    await page.goto(`${url}/app/admin/policy`);
    await page.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(page, 'frank@example.test');
    await expect(page.getByTestId('app-user-menu')).toHaveText('frank@example.test');
    const text = page.getByTestId('app-policy-text');
    await expect(text).toBeVisible();
    const version = await page.getByTestId('app-policy-version').textContent();

    // Save: the dialog asks, its Use button focused. Cancel: back on Save, the policy unchanged,
    // and the page says why.
    const save = page.getByTestId('app-policy-save');
    const dialog = page.getByTestId('app-step-up');
    await save.click();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('heading', { name: 'Confirm it’s you' })).toBeVisible();
    await expect(page.getByTestId('app-step-up-use')).toBeFocused();
    await page.getByTestId('app-step-up-cancel').click();
    await expect(dialog).toBeHidden();
    await expect(save).toBeFocused();
    await expect(page.getByTestId('app-policy-problems')).toHaveText('Confirm it’s you with your passkey, then try again.');
    await expect(page.getByTestId('app-policy-version')).toHaveText(version ?? '');

    // Again, and Use your passkey: frank has none, so the dialog sends him to Preferences.
    await save.click();
    await expect(dialog).toBeVisible();
    await page.getByTestId('app-step-up-use').click();
    await expect(page.getByTestId('app-step-up-message')).toHaveText(
      'This change needs a passkey, and you have none on this server. Add one in Preferences, then make the change again.',
    );
    await expect(page.getByTestId('app-step-up-add')).toBeFocused();
    await page.getByTestId('app-step-up-add').click();
    await expect(page).toHaveURL(`${url}/app/preferences`);
    await expect(dialog).toBeHidden();
    await page.getByTestId('app-passkey-add').click();
    await expect(page.getByTestId('app-passkeys-status')).toHaveText('Added a passkey.');

    // Back in the policy: Use your passkey saves it, and the next save within the window asks nothing.
    await page.goto(`${url}/app/admin/policy`);
    await expect(text).toBeVisible();
    await save.click();
    await expect(dialog).toBeVisible();
    await page.getByTestId('app-step-up-use').click();
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId('app-policy-said')).toHaveText(/^Saved: version \S+ is in force\.$/);
    await expect(save).toBeFocused();
    const put = page.waitForResponse((r) => r.url() === `${url}/api/v1/admin/policy` && r.request().method() === 'PUT');
    await save.click();
    expect((await put).status()).toBe(200);
    await expect(page.getByTestId('app-policy-said')).toHaveText(/^Saved: version \S+ is in force\.$/);
    await expect(dialog).toBeHidden();
    await context.close();
  } finally {
    await server.stop();
    rmSync(base, { recursive: true, force: true });
  }
});
