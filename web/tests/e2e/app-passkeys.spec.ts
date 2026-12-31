// A person's passkeys in the app's Preferences, on the
// login server as alice. Other tests add alice's passkeys meanwhile (the old page's passkeys.spec.ts,
// across workers and repeats), so the test finds its own passkey as the one the list gained, and its
// virtual authenticator holds that passkey alone.

import { expect, test } from '@playwright/test';

import { appSignedIn, appUrl, meOf } from './app-helpers.ts';
import { addVirtualAuthenticator, loginUrl } from './helpers.ts';

/** The passkeys' ids the list shows. */
async function listed(page: import('@playwright/test').Page): Promise<string[]> {
  return page
    .getByTestId('app-passkeys-list')
    .locator('li')
    .evaluateAll((items) => items.map((li) => (li as HTMLElement).dataset['testid']!.replace(/^app-passkey-/, '')));
}

test('a person adds a passkey in Preferences, signs in with it, and removes it @app', async ({ browser }) => {
  test.setTimeout(60_000);
  const page = await appSignedIn(browser, 'alice@example.test', 'preferences');
  await addVirtualAuthenticator(page);
  const section = page.getByTestId('app-prefs-passkeys');
  await expect(section.getByRole('heading', { name: 'Passkeys' })).toBeVisible();
  await expect(page.getByTestId('app-passkeys-list').or(page.getByTestId('app-passkeys-empty'))).toBeVisible();
  const before = (await page.getByTestId('app-passkeys-list').count()) === 0 ? [] : await listed(page);

  // Add: "Added a passkey.", and the list has it, never used.
  await page.getByTestId('app-passkey-add').click();
  await expect(page.getByTestId('app-passkeys-status')).toHaveText('Added a passkey.');
  await expect.poll(async () => (await listed(page)).filter((id) => !before.includes(id)).length).toBe(1);
  const id = (await listed(page)).find((one) => !before.includes(one))!;
  expect(id).toMatch(/^pk-[0-9a-f]{24}$/);
  await expect(page.getByTestId(`app-passkey-${id}`)).toContainText('never used');

  // Signed out, it signs alice in.
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-sign-out').click();
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  const me = await meOf(page);
  expect(me).toMatchObject({ email: 'alice@example.test', method: 'passkey' });

  // Remove it from the dialog: Cancel has the focus, Remove removes it.
  await page.goto(appUrl('preferences', loginUrl()));
  await expect(page.getByTestId(`app-passkey-${id}`)).toContainText('last used');
  await page.getByTestId(`app-passkey-remove-${id}`).click();
  await expect(page.getByTestId('app-passkey-remove-dialog')).toBeVisible();
  await expect(page.getByTestId('app-passkey-remove-cancel')).toBeFocused();
  await page.getByTestId('app-passkey-remove-confirm').click();
  await expect(page.getByTestId('app-passkey-remove-dialog')).toBeHidden();
  await expect(page.getByTestId('app-passkeys-status')).toHaveText('Removed the passkey.');
  await expect(page.getByTestId(`app-passkey-${id}`)).toHaveCount(0);

  // Signed out, the removed passkey no longer signs in: the alert says so.
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-sign-out').click();
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page.getByTestId('app-sign-in-error')).toHaveText('The passkey sign-in didn’t work. Try again, or use another way to sign in.');
  await expect(page.getByTestId('app-user-menu')).toHaveCount(0);
  await page.context().close();
});
