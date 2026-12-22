// What a person sees first, at 1280 × 800 and 375 × 740, in both themes, with
// axe-core's rules (as app-a11y.spec.ts runs them) and no page scrolling sideways.
// - Sign-in, an invitation and first run: a card in the window's middle, with Salsa's mark and name
//   over its heading; sign-in's ways in, the primary one first, and a failure's reason in the card;
//   the invitation's inviter, server and email, and one action; first run's steps.
// - The four states: not found, forbidden, an error with Retry, and offline, each an icon, a
//   sentence and the way on. Offline retries by itself once the browser is back online.
// As app-a11y's, axe's contexts bypass the CSP.

import { randomBytes } from 'node:crypto';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, idpSignIn, noSidewaysScroll, themed } from './app-helpers.ts';
import { type FirstRunServer, startFirstRun } from './first-run-helpers.ts';
import { addVirtualAuthenticator, loginUrl } from './helpers.ts';

const THEMES = ['light', 'dark'] as const;
const SIZES = [
  { width: 1280, height: 800 },
  { width: 375, height: 740 },
] as const;

let server: FirstRunServer | null = null;

test.afterEach(async () => {
  await server?.stop();
  server = null;
});

/** A themed page signed in to the login server's app as `email`. */
async function signedIn(browser: Browser, theme: Theme, email: string, path: string): Promise<Page> {
  const page = await themed(browser, theme);
  await page.goto(appUrl(path, loginUrl()));
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toBeAttached();
  return page;
}

/** The welcome card of the view `view`: in the window's middle, with the mark and the name. */
async function welcomed(page: Page, view: string, width: number): Promise<void> {
  const card = page.getByTestId(view).locator('.welcome-card');
  await expect(card).toBeVisible();
  await expect(card.getByTestId('app-welcome-brand')).toHaveText('Salsa');
  await expect(card.getByTestId('app-welcome-brand').locator('svg')).toBeVisible();
  await expect(card.getByRole('heading', { level: 1 })).toBeVisible();
  const box = (await card.boundingBox())!;
  expect(Math.abs(box.x - (width - box.x - box.width)), `${view}'s card is in the middle at ${width}`).toBeLessThanOrEqual(1);
  expect(box.width).toBeLessThanOrEqual(width);
}

test('sign-in, an invitation and first run are a welcome card, at a desktop and a phone size, in either theme, with no axe violation @app', async ({ browser }) => {
  test.setTimeout(240_000);
  server = await startFirstRun();
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await expect(page.locator('[data-testid="app-loading"]:visible')).toHaveCount(0);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}, ${page.viewportSize()?.width}): ${v}`);
    await noSidewaysScroll(page);
  };

  // An invitation of frank's, read on each page below (reading it uses nothing), withdrawn at the end.
  const email = `first-${randomBytes(4).toString('hex')}@example.test`;
  const frank = await signedIn(browser, 'light', 'frank@example.test', 'admin/users');
  await frank.getByTestId('app-admin-users-invite').click();
  await frank.getByTestId('app-admin-invite-email').fill(email);
  await frank.getByTestId('app-admin-invite-name').fill('First Minutes');
  await frank.getByTestId('app-admin-invite-submit').click();
  const link = await frank.getByTestId('app-admin-invite-link').inputValue();
  await frank.getByTestId('app-admin-invite-done').click();

  try {
    for (const theme of THEMES) {
      const page = await themed(browser, theme);
      await addVirtualAuthenticator(page);
      for (const size of SIZES) {
        await page.setViewportSize(size);

        // Sign-in: no tagline (the Product sign-off), the identity provider's way first (primary), then a passkey's.
        await page.goto(appUrl('sign-in', loginUrl()));
        await welcomed(page, 'app-sign-in', size.width);
        await expect(page.getByTestId('app-sign-in').getByText(/with you in charge/)).toHaveCount(0);
        const methods = page.locator('.sign-in-methods > *');
        await expect(methods).toHaveCount(2);
        await expect(methods.nth(0)).toHaveAttribute('data-testid', 'app-sign-in-oidc');
        await expect(methods.nth(0)).toHaveClass(/primary/);
        await expect(methods.nth(1)).toHaveAttribute('data-testid', 'app-sign-in-passkey');
        await check(page, 'sign-in', theme);
        // A failed one: its reason in the card, and Try again.
        await page.goto(appUrl('sign-in?login_error=login_failed', loginUrl()));
        await welcomed(page, 'app-sign-in', size.width);
        await expect(page.locator('.welcome-card').getByTestId('app-sign-in-error')).toHaveText('The sign-in failed. Try again, or ask your administrator.');
        await expect(page.locator('.welcome-card').getByTestId('app-sign-in-again')).toBeVisible();
        await check(page, 'sign-in, failed', theme);

        // An invitation: who invited them, to what, as whom, and one action.
        await page.goto(link);
        await welcomed(page, 'app-invite', size.width);
        await expect(page.getByTestId('app-invite-who')).toContainText(`invited you to Salsa at ${new URL(link).host} as ${email}.`);
        await expect(page.getByTestId('app-invite').getByRole('button')).toHaveText(['Add a passkey and sign in']);
        await check(page, 'an invitation', theme);
        // Refused (a code that is no invitation's): its reason and the way to sign in, in the card.
        await page.goto(appUrl('invite#code=AAAA-AAAA-AAAA-AAAA-AAAA', loginUrl()));
        await welcomed(page, 'app-invite', size.width);
        await expect(page.getByTestId('app-invite-refused')).toBeVisible();
        await check(page, 'an invitation, refused', theme);

        // First run: its steps, the admin's passkey the current one, and its form.
        await page.goto(`${server.url}/app/setup`);
        await welcomed(page, 'app-first-run', size.width);
        await expect(page.getByTestId('app-first-run-steps').locator('[aria-current="step"]')).toHaveText('1Your admin passkey');
        await expect(page.getByTestId('app-first-run-form')).toBeVisible();
        await check(page, 'first run', theme);
        // Done already (the login server's): the way to sign in.
        await page.goto(appUrl('setup', loginUrl()));
        await welcomed(page, 'app-first-run', size.width);
        await expect(page.getByTestId('app-first-run-done')).toBeVisible();
        await check(page, 'first run, done', theme);
      }
      await page.context().close();
    }
  } finally {
    await frank.getByTestId(`app-admin-invitation-${email}-withdraw`).click();
    await frank.getByTestId('app-admin-withdraw-confirm').click();
    await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toHaveCount(0);
    await frank.context().close();
  }
  expect(found).toEqual([]);
});

test('not found, forbidden, an error and offline are each an icon, a sentence and the way on, in either theme, with no axe violation @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}, ${page.viewportSize()?.width}): ${v}`);
    await noSidewaysScroll(page);
  };
  /** The state `testId`: its icon, its sentence, and its way on, `action`. */
  const state = async (page: Page, testId: string, text: string | RegExp, action: string) => {
    const root = page.getByTestId(testId);
    await expect(root).toBeVisible();
    await expect(root.locator('svg.ds-icon')).toBeVisible();
    await expect(root.locator('.state-text')).toHaveText(text);
    await expect(root.getByTestId(action)).toBeVisible();
  };

  for (const theme of THEMES) {
    const alice = await signedIn(browser, theme, 'alice@example.test', '');
    const dev = await themed(browser, theme);
    for (const size of SIZES) {
      await alice.setViewportSize(size);
      await dev.setViewportSize(size);

      // Not found, and its way home.
      await alice.goto(appUrl('nothing/here', loginUrl()));
      await state(alice, 'app-not-found', 'There is nothing at this address.', 'app-not-found-home');
      await check(alice, 'not found', theme);

      // Forbidden: an admin's page, for alice.
      await alice.goto(appUrl('admin/users', loginUrl()));
      await state(alice, 'app-forbidden', 'Only an admin of this server can see this.', 'app-forbidden-home');
      await expect(alice.getByTestId('app-forbidden')).not.toHaveAttribute('role', 'alert');
      await check(alice, 'forbidden', theme);
      await alice.getByTestId('app-forbidden-home').click();
      await expect(alice.getByTestId('app-home')).toBeVisible();

      // An error: the user's read fails once; Retry reads it again.
      let fail = true;
      await dev.route('**/api/v1/me', (route) => (fail ? route.fulfill({ status: 500, contentType: 'application/problem+json', body: JSON.stringify({ code: 'internal', title: 'x' }) }) : route.continue()));
      await dev.goto(appUrl('preferences'));
      await state(dev, 'app-error', /./, 'app-error-retry');
      await expect(dev.getByTestId('app-error')).toHaveAttribute('role', 'alert');
      await check(dev, 'an error', theme);
      fail = false;
      await dev.getByTestId('app-error-retry').click();
      await expect(dev.getByTestId('app-prefs-form')).toBeVisible();
      await dev.unroute('**/api/v1/me');

      // Offline: the admin's chunk loaded once, then Connections read with the browser offline.
      await dev.goto(appUrl('admin/targets'));
      await expect(dev.getByTestId('app-admin-table')).toBeVisible();
      await expect(dev.locator('[data-testid="app-loading"]:visible')).toHaveCount(0);
      await dev.goto(appUrl(''));
      await expect(dev.getByTestId('app-home')).toBeVisible();
      await dev.context().setOffline(true);
      await dev.evaluate(() => {
        const a = document.createElement('a');
        a.href = '/app/admin/targets';
        document.body.append(a);
        a.click();
        a.remove();
      });
      await state(dev, 'app-offline', 'You’re offline. Salsa tries again when your connection is back.', 'app-offline-retry');
      await expect(dev.getByTestId('app-offline')).toHaveAttribute('role', 'alert');
      await check(dev, 'offline', theme);
      // Back online, it reads again by itself.
      await dev.context().setOffline(false);
      await expect(dev.getByTestId('app-admin-table')).toBeVisible();
      await expect(dev.getByTestId('app-offline')).toHaveCount(0);
      await expect(dev.getByTestId('app-error')).toHaveCount(0);
      await expect(dev.locator('[data-testid="app-loading"]:visible')).toHaveCount(0);
    }
    await alice.context().close();
    await dev.context().close();
  }
  expect(found).toEqual([]);
});
