// The app's shell on the `--dev` server, and on the login server for
// sign-in: every route from its deep link and on reload, Back and Forward, the titles and the
// focus on each view's heading; the user's menu from the keyboard, with the theme it keeps; and
// the loading and error states, with the Retry.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, expectTitle, focused, headingFocused, menuKeys, sessionOpen } from './app-helpers.ts';
import { loginUrl } from './helpers.ts';

/** The focus after navigation: the view's heading; a session's goes on into its element once it
 * is ready (salsa-ready). */
async function viewFocused(page: Page, root: string): Promise<void> {
  if (root !== 'app-session') return headingFocused(page);
  await sessionOpen(page);
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
}

/** Each route, by its deep link: the view's root, its heading and the title. */
const ROUTES = [
  { path: '', root: 'app-home', heading: 'Targets', title: 'Targets · Salsa' },
  { path: '?q=dev', root: 'app-home', heading: 'Targets', title: 'Targets · Salsa' },
  { path: 'targets/dev-ssh', root: 'app-session', heading: 'dev-ssh', title: 'dev-ssh · Salsa' },
  { path: 'gallery', root: 'app-gallery', heading: 'Gallery', title: 'Gallery · Salsa' },
  { path: 'nothing/here', root: 'app-not-found', heading: 'Not found', title: 'Not found · Salsa' },
  { path: 'targets/a/b', root: 'app-not-found', heading: 'Not found', title: 'Not found · Salsa' },
] as const;

test('every route of the app loads from its deep link, and an unknown path shows not found @app', async ({ page, browser }) => {
  for (const route of ROUTES) {
    for (const how of ['link', 'reload'] as const) {
      if (how === 'link') await page.goto(appUrl(route.path));
      else await page.reload();
      await expect(page.getByTestId(route.root), `${route.path} by ${how}`).toBeVisible();
      await expect(page.getByTestId('app-shell')).toBeVisible();
      await expect(page.locator('main h1')).toHaveText(route.heading);
      await expectTitle(page, route.title);
      await viewFocused(page, route.root);
      await expect(page).toHaveURL(appUrl(route.path));
    }
  }
  // The query is the search's value; a link home from not found.
  await page.goto(appUrl('?q=dev'));
  await expect(page.getByTestId('salsa-targets-search')).toHaveValue('dev');
  await page.goto(appUrl('nothing'));
  await page.getByTestId('app-not-found-home').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await headingFocused(page);
  await expectTitle(page, 'Targets · Salsa');
  // /app answers /app/.
  await page.goto(`${new URL(appUrl()).origin}/app`);
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  // In-app navigation, then Back and Forward: each sets the title and focuses the heading.
  await expect(page.getByTestId('app-nav-targets')).toHaveAttribute('aria-current', 'page');
  await page.getByTestId('salsa-target-dev-ssh').click();
  await expect(page).toHaveURL(appUrl('targets/dev-ssh'));
  await expect(page.getByTestId('app-session-target')).toHaveText('dev-ssh');
  await expectTitle(page, 'dev-ssh · Salsa');
  await viewFocused(page, 'app-session');
  await expect(page.getByTestId('app-nav-targets')).not.toHaveAttribute('aria-current', 'page');
  await page.goBack();
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expectTitle(page, 'Targets · Salsa');
  await headingFocused(page);
  await page.goForward();
  await expect(page).toHaveURL(appUrl('targets/dev-ssh'));
  await expect(page.getByTestId('app-session')).toBeVisible();
  await expectTitle(page, 'dev-ssh · Salsa');
  await viewFocused(page, 'app-session');
  await page.getByTestId('app-nav-home').click();
  await expect(page).toHaveURL(appUrl());
  await headingFocused(page);
  // A target nobody has: the session view's not-found state.
  await page.goto(appUrl('targets/no-such-target'));
  await expect(page.getByTestId('app-not-found')).toContainText('No target no-such-target, or you may not use it.');
  await expectTitle(page, 'no-such-target · Salsa');

  // Sign-in, on the login server, signed out: its deep link and reload; the views that need a
  // user replace themselves with sign-in, which keeps their way back.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const signedOut = await context.newPage();
  for (const how of ['link', 'reload'] as const) {
    if (how === 'link') await signedOut.goto(appUrl('sign-in', loginUrl()));
    else await signedOut.reload();
    await expect(signedOut.getByTestId('app-sign-in')).toBeVisible();
    await expectTitle(signedOut, 'Sign in · Salsa');
    await headingFocused(signedOut);
  }
  await signedOut.goto(appUrl('?q=lab', loginUrl()));
  await expect(signedOut).toHaveURL(appUrl(`sign-in?return_to=${encodeURIComponent('/app/?q=lab')}`, loginUrl()));
  await expect(signedOut.getByTestId('app-sign-in')).toBeVisible();
  await expect(signedOut.getByTestId('app-sign-in-oidc')).toHaveAttribute(
    'href',
    `/auth/oidc/start?return_to=${encodeURIComponent('/app/?q=lab')}`,
  );
  await signedOut.goto(appUrl('targets/dev-ssh', loginUrl()));
  await expect(signedOut).toHaveURL(appUrl(`sign-in?return_to=${encodeURIComponent('/app/targets/dev-ssh')}`, loginUrl()));
  // The gallery and not found need no user.
  await signedOut.goto(appUrl('gallery', loginUrl()));
  await expect(signedOut.getByTestId('app-gallery')).toBeVisible();
  await signedOut.goto(appUrl('nothing', loginUrl()));
  await expect(signedOut.getByTestId('app-not-found')).toBeVisible();
  await expect(signedOut.getByTestId('app-user-menu')).toHaveCount(0);
  await context.close();
});

test('the user menu works from the keyboard, and the theme it sets is kept @app', async ({ page }) => {
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  const html = page.locator('html');
  const button = page.getByTestId('app-user-menu');
  await expect(button).toHaveText('dev (dev mode)');
  // From the heading, Shift+Tab reaches the menu's button: the banner comes before main.
  await headingFocused(page);
  await page.keyboard.press('Shift+Tab');
  await expect(button).toBeFocused();
  // The third-party notices are the menu's last item (in --dev, which has no sign-out).
  const items = ['app-menu-theme-light', 'app-menu-theme-dark', 'app-menu-theme-system', 'app-menu-preferences', 'app-menu-licences'];
  await menuKeys(page, button, items);
  // --dev has no sign-out.
  await expect(page.getByTestId('app-menu-sign-out')).toHaveCount(0);
  for (const id of items.slice(0, 3)) await expect(page.getByTestId(id)).toHaveAttribute('role', 'menuitemradio');
  await expect(page.getByTestId('app-menu-theme-system')).toHaveAttribute('aria-checked', 'true');

  // Dark: Enter opens, ArrowDown to it, Enter chooses; the focus is back on the button.
  await page.keyboard.press('Enter');
  await page.keyboard.press('ArrowDown');
  await expect(page.getByTestId('app-menu-theme-dark')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(button).toBeFocused();
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(html).toHaveAttribute('data-theme', 'dark');
  expect(await page.evaluate(() => localStorage.getItem('salsa.theme'))).toBe('dark');
  await expect(page.getByTestId('app-menu-theme-dark')).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByTestId('app-menu-theme-system')).toHaveAttribute('aria-checked', 'false');
  const darkBg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor);
  // Kept across a reload.
  await page.reload();
  await expect(html).toHaveAttribute('data-theme', 'dark');
  await expect(page.getByTestId('app-menu-theme-dark')).toHaveAttribute('aria-checked', 'true');
  // Light, with Space.
  await button.focus();
  await page.keyboard.press(' ');
  await expect(page.getByTestId('app-menu-theme-light')).toBeFocused();
  await page.keyboard.press(' ');
  await expect(html).toHaveAttribute('data-theme', 'light');
  expect(await page.evaluate(() => localStorage.getItem('salsa.theme'))).toBe('light');
  const lightBg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor);
  expect(lightBg).not.toBe(darkBg);
  // System: no key, and the system's scheme, followed while chosen. (ArrowUp opens on the last
  // item, the third-party notices; the next is Preferences, and the one after reaches System.)
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await expect(page.getByTestId('app-menu-theme-system')).toBeFocused();
  await page.keyboard.press('Enter');
  expect(await page.evaluate(() => localStorage.getItem('salsa.theme'))).toBeNull();
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect(html).toHaveAttribute('data-theme', 'dark');
  await page.emulateMedia({ colorScheme: 'light' });
  await expect(html).toHaveAttribute('data-theme', 'light');
  await page.reload();
  await expect(html).toHaveAttribute('data-theme', 'light');
  await expect(page.getByTestId('app-menu-theme-system')).toHaveAttribute('aria-checked', 'true');
});

test('the app shows its loading and error states, and retries @app', async ({ page }) => {
  let release: () => void = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  let calls = 0;
  await page.route((url) => url.pathname === '/api/v1/me', async (route) => {
    calls += 1;
    if (calls > 1) return route.continue();
    await held;
    return route.fulfill({
      status: 500,
      contentType: 'application/problem+json',
      body: JSON.stringify({
        type: 'about:blank',
        title: 'Internal Server Error',
        status: 500,
        detail: 'the test failed it',
        code: 'internal',
        retryable: false,
        errors: null,
      }),
    });
  });
  await page.goto(appUrl());
  // Held: loading, a status, under the view's heading.
  const loading = page.getByTestId('app-loading');
  await expect(loading).toBeVisible();
  await expect(loading).toHaveAttribute('role', 'status');
  await expect(loading).toHaveAccessibleName('Loading…');
  await expect(page.getByTestId('app-home')).toBeVisible();
  await headingFocused(page);
  // Failed: the error, an alert with the problem's words, and Retry.
  release();
  const error = page.getByTestId('app-error');
  await expect(error).toBeVisible();
  await expect(error).toHaveAttribute('role', 'alert');
  await expect(error).toContainText('The server failed. Try again.');
  await expect(page.getByTestId('app-loading')).toHaveCount(0);
  await expect(page.getByTestId('app-user-menu')).toHaveCount(0);
  // Retry loads the view again: the user, then home's list.
  await page.getByTestId('app-error-retry').click();
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await expect(page.getByTestId('app-error')).toHaveCount(0);
  await expect(page.getByTestId('app-user-menu')).toHaveText('dev (dev mode)');
  expect(calls).toBe(2);
  // A list that fails has its own error and Retry. Only the search's request fails: home's task box
  // reads the targets too (`?limit=200`), on its own time, and must not take the failure.
  let listCalls = 0;
  await page.route((url) => url.pathname === '/api/v1/targets' && url.searchParams.get('q') === 'dev', (route) => {
    listCalls += 1;
    if (listCalls > 1) return route.continue();
    return route.fulfill({
      status: 503,
      contentType: 'application/problem+json',
      body: JSON.stringify({
        type: 'about:blank',
        title: 'Service Unavailable',
        status: 503,
        detail: 'busy',
        code: 'busy',
        retryable: true,
        errors: null,
      }),
    });
  });
  await page.getByTestId('salsa-targets-search').fill('dev');
  await expect(page.getByTestId('salsa-targets-error')).toContainText('The server is busy. Try again shortly.');
  await page.getByTestId('salsa-targets-retry').click();
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
});

test('a page open while Salsa was updated says so where a view is gone, and Retry loads the new page @app', async ({ page }) => {
  await page.goto(appUrl(''));
  await expect(page.getByTestId('app-home')).toBeVisible();
  // The next version's server: it answers, and has none of this page's chunks.
  await page.route('**/app/assets/*', (route) => route.fulfill({ status: 404, body: 'not found' }));
  await page.getByTestId('app-nav-users').click();
  const error = page.getByTestId('app-error');
  await expect(error).toContainText('Salsa may have been updated since you opened it');
  await page.unroute('**/app/assets/*');
  const loaded = page.waitForEvent('load');
  await page.getByTestId('app-error-retry').click();
  await loaded;
  await expect(page.locator('main h1')).toHaveText('Users');
  await expect(error).toHaveCount(0);
});
