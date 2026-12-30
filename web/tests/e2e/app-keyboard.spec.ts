// The narrow window: the app from the
// keyboard alone, in the dark theme, at a tablet's 768 × 1024. Every step is `page.keyboard`: the
// theme from the user's menu, the search, a vnc desktop opened from the list that takes keys, the
// escape chord to the toolbar, and Close, on the `--dev` server, where each desktop test adds its
// own target; then signing out from the user's menu, on the login server (signed in through the
// IdP's own form first), whose users' targets other tests count exactly, so nothing is added there.
// Every control the walk reaches shows its focus ring, and no route scrolls sideways.

import { existsSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, focused, headingFocused, insideWindow, noSidewaysScroll, ringed, sessionOpen } from './app-helpers.ts';
import { type Desktop, desktopFor, env, x11 } from './desktop-helpers.ts';
import { loginUrl, stubWaiting } from './helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test("the demo from the keyboard alone, in the dark theme, at a tablet's width @app", async ({ browser }) => {
  test.setTimeout(60_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  const viewport = { width: 768, height: 1024 };
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport });
  const page = await context.newPage();
  const keys = page.keyboard;
  // Nothing waits for the person and no run has ended, whatever other tests left on the server: each
  // of theirs is more stops before the search.
  await stubWaiting(page, () => ({}));
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await headingFocused(page);
  await noSidewaysScroll(page);

  // The dark theme, from the user's menu: Shift+Tab from the heading reaches its button.
  await keys.press('Shift+Tab');
  await expect(page.getByTestId('app-user-menu')).toBeFocused();
  await ringed(page);
  await keys.press('Enter');
  await expect(page.getByTestId('app-menu-theme-light')).toBeFocused();
  await insideWindow(page, ['app-menu-theme-light', 'app-menu-theme-dark', 'app-menu-theme-system']);
  await keys.press('ArrowDown');
  await expect(page.getByTestId('app-menu-theme-dark')).toBeFocused();
  await ringed(page);
  await keys.press('Enter');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(page.getByTestId('app-user-menu')).toBeFocused();

  // Home's task box and what needs the person first, each control with its ring (what the
  // box holds depends on the providers and skills other tests add meanwhile); then an admin's count
  // of the live sessions (Live sessions and the audit log) and its link, then the search, then the
  // desktop's link, by Tab; Enter opens it.
  await expect(page.getByTestId('app-live-now-link')).toBeVisible();
  await keys.press('Tab');
  await expect(page.getByTestId('app-runs-new').or(page.getByTestId('app-home-now')).or(page.getByTestId('app-home-at-work')).locator(':focus')).toHaveCount(1);
  for (let k = 0; k < 20 && (await focused(page)) !== 'app-live-now-link'; k += 1) {
    await ringed(page);
    await keys.press('Tab');
  }
  await expect(page.getByTestId('app-live-now-link')).toBeFocused();
  await ringed(page);
  await keys.press('Tab');
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
  await ringed(page);
  await keys.type(desktop.target);
  await expect(page).toHaveURL(appUrl(`?q=${desktop.target}`));
  await expect(page.getByTestId(`salsa-target-${desktop.target}`)).toBeVisible();
  await expect(page.getByTestId('salsa-targets-list').locator('a')).toHaveCount(1);
  await noSidewaysScroll(page);
  await keys.press('Tab');
  await expect(page.getByTestId(`salsa-target-${desktop.target}`)).toBeFocused();
  await ringed(page);
  await keys.press('Enter');
  await expect(page).toHaveURL(appUrl(`targets/${desktop.target}`));
  await sessionOpen(page);
  // The desktop has the keyboard once it is ready; keys reach the xterm under the X pointer (put
  // there on the testenv's display: the walk itself has no mouse).
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  x11(v, 'xdotool', ['mousemove', '200', '100']);
  const marker = `appkeys${Date.now()}`;
  await keys.type(`touch ${marker}`);
  await keys.press('Enter');
  await expect.poll(() => existsSync(path.join(v.dir, marker)), { timeout: 5000 }).toBe(true);
  await noSidewaysScroll(page);

  // The escape chord leaves it for the bar's actions; Tab to the Session menu, ArrowUp to its last
  // item, Close, and Enter: home, in the search.
  await keys.press('Control+Alt+Shift+Enter');
  await expect(page.getByTestId('app-session-fullscreen')).toBeFocused();
  await ringed(page);
  await keys.press('Tab');
  await expect(page.getByTestId('app-session-menu')).toBeFocused();
  await ringed(page);
  await keys.press('ArrowUp');
  await expect(page.getByTestId('app-session-close')).toBeFocused();
  await ringed(page);
  await keys.press('Enter');
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
  await expect(page.getByTestId('app-session-desktop')).toHaveCount(0);
  for (const route of ['gallery', 'nothing/here']) {
    await page.goto(appUrl(route));
    await expect(page.locator('main h1')).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
    await noSidewaysScroll(page);
  }
  await context.close();

  // On the login server, alice: the dark theme again (it is kept per origin), then signing out
  // from the user's menu: End to Sign out, Enter.
  const alice = await appSignedIn(browser, 'alice@example.test', '', { viewport });
  await signOutByKeys(alice);
});

/** From home, signed in: the dark theme, then Sign out, by the user's menu and keys alone. */
async function signOutByKeys(page: Page): Promise<void> {
  const keys = page.keyboard;
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await headingFocused(page);
  await keys.press('Shift+Tab');
  await expect(page.getByTestId('app-user-menu')).toBeFocused();
  await keys.press('Enter');
  await keys.press('ArrowDown');
  await expect(page.getByTestId('app-menu-theme-dark')).toBeFocused();
  await keys.press('Enter');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await noSidewaysScroll(page);
  // The focus is back on the menu's button.
  await expect(page.getByTestId('app-user-menu')).toBeFocused();
  await keys.press('Enter');
  await keys.press('End');
  await expect(page.getByTestId('app-menu-sign-out')).toBeFocused();
  await insideWindow(page, ['app-menu-theme-light', 'app-menu-theme-dark', 'app-menu-theme-system', 'app-menu-sign-out']);
  await ringed(page);
  await keys.press('Enter');
  await expect(page).toHaveURL(appUrl('sign-in', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await noSidewaysScroll(page);
  // Tab reaches the sign-in link, within the page's few controls, once they are there: the view
  // shows Loading until `/auth/methods` answers, and Tabs pressed before then pass a page with no
  // link on it.
  await expect(page.getByTestId('app-sign-in-oidc')).toBeVisible();
  for (let i = 0; i < 4 && (await focused(page)) !== 'app-sign-in-oidc'; i += 1) await keys.press('Tab');
  await expect(page.getByTestId('app-sign-in-oidc')).toBeFocused();
  await ringed(page);
  // Home is sign-in again.
  await page.goto(appUrl('', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();

  await page.goto(appUrl('sign-in?login_error=login_denied', loginUrl()));
  await expect(page.locator('main h1')).toBeVisible();
  await noSidewaysScroll(page);
  await page.context().close();
}
