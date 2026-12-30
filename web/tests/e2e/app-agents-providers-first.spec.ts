// A new server's first need: while the server has no LLM provider, no
// person can give an agent a task. An admin's Agents (from the navigation) says so at its top, and
// its Set up a provider opens LLM providers' dialog there; home's Add a provider opens the same
// dialog. Set up, Agents is as before; removed in another tab, Agents says so again when its tab
// comes back. On the --dev server (an admin), whose provider lists the page sees with only this
// test's provider in them (`onlyRunsOn`, and the admin's list): the suite runs three times over on
// several workers against one server.

import { expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { type Vendor, answerItems, onlyRunsOn, providerName, removeProvider, startVendor } from './app-runs-helpers.ts';
import { env, sshTargetFor } from './desktop-helpers.ts';

let vendor: Vendor | null = null;

test.afterEach(() => {
  vendor?.stop();
  vendor = null;
});

test('while the server has no LLM provider, an admin is one click from Set up a provider at Agents and on home; with one, Agents is as before @app', async ({ page }) => {
  test.setTimeout(120_000);
  const on = sshTargetFor(env('SALSA_E2E_STATE'), [], 'providers-first');
  vendor = await startVendor(['say', 'Done.', 'done']);
  const provider = providerName();
  const mine = new Set([provider]);
  const dialog = page.getByTestId('app-providers-edit-dialog');
  const none = page.getByTestId('app-agents-no-provider');
  /** Agents read the server's providers (the admin's list), as the page asked. */
  const providersRead = () => page.waitForResponse((r) => new URL(r.url()).pathname === '/api/v1/admin/providers' && r.request().method() === 'GET');
  try {
    await onlyRunsOn(page, new Set([on.target]), mine);
    await answerItems(page, '/api/v1/admin/providers', (items) => items.filter((p) => mine.has(p['name'] as string)));

    // From the navigation: Agents says there is none, and Set up a provider opens its dialog on
    // LLM providers.
    await page.goto(appUrl());
    await page.getByTestId('app-nav-agents').click();
    await expect(page).toHaveURL(appUrl('admin/agents'));
    await expect(none).toContainText('No LLM provider is set up yet: Salsa’s own agents need one. An agent of your own doesn’t.');
    const add = none.getByRole('link', { name: 'Set up a provider' });
    await add.click();
    await expect(page).toHaveURL(appUrl('admin/providers'));
    await expect(page.getByTestId('app-agents-nav-providers')).toHaveAttribute('aria-current', 'page');
    await expect(dialog).toBeVisible();
    await expect(dialog.getByTestId('app-providers-edit-key')).toBeFocused();
    // Closed, the focus is on the page, not lost (its opener was on Agents).
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(page.locator('main h1')).toBeFocused();

    // From home's sentence: the same dialog, where the admin sets one up.
    await page.goto(appUrl());
    const why = page.getByTestId('app-runs-new-no-provider');
    await expect(why).toContainText('No LLM provider is set up yet');
    await why.getByRole('link', { name: 'Add a provider' }).click();
    await expect(page).toHaveURL(appUrl('admin/providers'));
    await expect(dialog.getByTestId('app-providers-edit-key')).toBeFocused();
    await dialog.getByTestId('app-providers-edit-name').fill(provider);
    await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
    await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
    await dialog.getByTestId('app-providers-save').click();
    await expect(page.getByTestId('app-providers-status')).toHaveText(`Set up ${provider}.`);

    // With one, Agents is as before: Service principals, with nothing said of providers.
    const read = providersRead();
    await page.getByTestId('app-agents-nav-principals').click();
    await read;
    await expect(page).toHaveURL(appUrl('admin/agents'));
    await expect(page.getByTestId('app-agents-count')).not.toHaveText('');
    await expect(none).toHaveCount(0);

    // Removed in another tab: back in this one, Agents says so again.
    await removeProvider(page, provider);
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await expect(none).toBeVisible();
  } finally {
    await removeProvider(page, provider);
    on.done();
  }
});
