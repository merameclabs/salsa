// The server's root: it sends the browser to the app, with the page's own parameters, and a
// failed sign-in's link (`/?login_error=CODE`, where a sign-in that didn't start in the app
// ends) to the app's sign-in view with its reason.

import { expect, test } from '@playwright/test';

import { appSignIn, appUrl } from './app-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

/** The link `?QUERY` on the server at `base`: its root. */
function rootLink(base: string, query: string): string {
  return `${base}/?${query}`;
}

test('the server root opens the app', async ({ page }) => {
  await page.goto(`${salsaUrl()}/`);
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  // A query of the page's own parameters (its transport, say) opens the app's home, and carries
  // them there, which the app reads when it loads.
  await page.goto(rootLink(salsaUrl(), 'transport=wss'));
  await expect(page).toHaveURL(appUrl('?transport=wss'));
  await expect(page.getByTestId('app-home')).toBeVisible();
});

test('an old sign-in failure opens the app\'s sign-in with its reason', async ({ page }) => {
  await page.goto(rootLink(loginUrl(), 'login_error=login_expired'));
  await expect(page).toHaveURL(appUrl('sign-in?login_error=login_expired', loginUrl()));
  await expect(page.getByTestId('app-sign-in-error')).toHaveText('The sign-in took too long or was started elsewhere. Sign in again.');
  // And the sign-in works from there.
  await appSignIn(page, 'alice@example.test');
});
