// A new server's first need: while the server has no model provider, no
// person can give an agent a task. An admin's Agents (from the navigation) says so at its top, and
// its Set up a provider, the page's one main action (Add an agent is plain until a provider
// exists), opens Model providers' dialog there; home's Set up a provider opens the same
// dialog, and Give a task on a target's card says what is missing, by the target's name. Set up,
// Agents is as before, and nothing warns about a provider that works; removed in another tab, Agents says so again when its tab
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
    // Model providers.
    await page.goto(appUrl());
    await page.getByTestId('app-nav-agents').click();
    await expect(page).toHaveURL(appUrl('admin/agents'));
    await expect(none).toContainText('No model provider yet, so no one can give an agent a task. The agents below need none.');
    const add = none.getByRole('link', { name: 'Set up a provider' });
    // It is the one main action a person sees there: Add an agent, for an agent with its own key, is plain.
    await expect(add).toHaveClass(/\bprimary\b/);
    await expect(page.getByTestId('app-agents-add')).not.toHaveClass(/\bprimary\b/);
    await expect(page.locator('main .ds-button.primary:visible')).toHaveCount(1);
    await add.click();
    await expect(page).toHaveURL(appUrl('admin/providers'));
    await expect(page.getByTestId('app-agents-nav-providers')).toHaveAttribute('aria-current', 'page');
    await expect(dialog).toBeVisible();
    await expect(dialog.getByTestId('app-providers-edit-key')).toBeFocused();
    // Closed, the focus is on the page, not lost (its opener was on Agents).
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(page.locator('main h1')).toBeFocused();
    // With no provider there is nothing to transcribe with: Speech to text isn't offered yet.
    await expect(page.getByTestId('app-providers-empty')).toBeVisible();
    await expect(page.getByTestId('app-speech')).toHaveCount(0);

    // At a phone's width the sub-navigation is one row that scrolls sideways, the current page's
    // link in sight, and the page itself doesn't scroll sideways.
    const size = page.viewportSize();
    await page.setViewportSize({ width: 390, height: 800 });
    await page.getByTestId('app-agents-nav-settings').evaluate((a) => a.scrollIntoView({ inline: 'nearest', block: 'nearest' }));
    await page.getByTestId('app-agents-nav-settings').click();
    await expect(page).toHaveURL(appUrl('admin/settings'));
    const row = await page.locator('nav.people-nav').evaluate((nav) => {
      const links = Array.from(nav.querySelectorAll('a'), (a) => a.getBoundingClientRect());
      const current = nav.querySelector('[aria-current=page]')!.getBoundingClientRect();
      return { tops: new Set(links.map((r) => Math.round(r.top))).size, left: current.left, right: current.right, page: document.documentElement.scrollWidth };
    });
    expect(row.tops, 'the rows of the sub-navigation').toBe(1);
    expect(row.left).toBeGreaterThanOrEqual(0);
    expect(row.right).toBeLessThanOrEqual(390);
    expect(row.page).toBeLessThanOrEqual(390);
    if (size !== null) await page.setViewportSize(size);

    // From home's sentence: the same dialog, where the admin sets one up.
    await page.goto(appUrl());
    const why = page.getByTestId('app-runs-new-no-provider');
    await expect(why).toContainText('No model provider yet. Set one up, and agents can take tasks.');
    // Give a task on a target's card: the sentence names the target, and Set up a provider is
    // the main action, in view.
    await expect(why.getByRole('link', { name: 'Set up a provider' })).not.toHaveClass(/\bprimary\b/);
    await page.getByTestId(`salsa-task-${on.target}`).click();
    await expect(why).toContainText(`To give a task on ${on.target}, set up a model provider first.`);
    await expect(why).toBeFocused();
    await expect(why.getByRole('link', { name: 'Set up a provider' })).toHaveClass(/\bprimary\b/);
    await expect(why.getByRole('link', { name: 'Set up a provider' })).toBeInViewport();
    await why.getByRole('link', { name: 'Set up a provider' }).click();
    await expect(page).toHaveURL(appUrl('admin/providers'));
    await expect(dialog.getByTestId('app-providers-edit-key')).toBeFocused();
    // A new provider asks for its API and its key alone, and says the model agents will use: the
    // rest is under More options, closed.
    await expect(dialog.getByTestId('app-providers-edit-more')).not.toHaveAttribute('open');
    await expect(dialog.getByTestId('app-providers-edit-name')).toBeHidden();
    await expect(dialog.getByTestId('app-providers-edit-url')).toBeHidden();
    await expect(dialog).toContainText('Agents use claude-opus-5-5.');
    await dialog.getByTestId('app-providers-edit-more-summary').click();
    await expect(dialog.getByTestId('app-providers-edit-name')).toHaveValue('claude');
    await dialog.getByTestId('app-providers-edit-name').fill(provider);
    await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
    await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
    await dialog.getByTestId('app-providers-save').click();
    await expect(page.getByTestId('app-providers-status')).toHaveText(`${provider} is set up.`);
    // Once it answers, a line leads back to home, where the task box now is.
    await expect(page.getByTestId('app-providers-tested')).toHaveText(`${provider} works: it answered.`);
    const next = page.getByTestId('app-providers-next-task');
    await expect(next).toHaveText('Give an agent a task');
    await expect(next).toHaveAttribute('href', new URL(appUrl()).pathname);
    await expect(page.getByTestId('app-speech')).toBeVisible();

    // With one, Agents is as before: its agents, with nothing said of providers.
    const read = providersRead();
    await page.getByTestId('app-agents-nav-principals').click();
    await read;
    await expect(page).toHaveURL(appUrl('admin/agents'));
    await expect(page.getByTestId('app-agents-count')).not.toHaveText('');
    await expect(none).toHaveCount(0);
    await expect(page.getByTestId('app-agents-add')).toHaveClass(/\bprimary\b/);

    // Removed in another tab: back in this one, Agents says so again.
    await removeProvider(page, provider);
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
    await expect(none).toBeVisible();
    await expect(page.getByTestId('app-agents-add')).not.toHaveClass(/\bprimary\b/);
  } finally {
    await removeProvider(page, provider);
    on.done();
  }
});
