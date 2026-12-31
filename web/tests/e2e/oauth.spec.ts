import { randomBytes } from 'node:crypto';

import { type Page, type Request, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, expectTitle, idpSignIn } from './app-helpers.ts';
import { type App, authorizeUrl, loginUrl, registerApp } from './helpers.ts';

// Hosted MCP clients: an app's authorization request, the consent page, and Connected
// apps, in login mode (SALSA_LOGIN_URL, where alice holds dev-ssh). Each test registers a client
// of its own (`salsa client add`), since the suite runs three times over on two workers against
// one server. The app's loopback redirect is a server of the test's, which answers any request
// with a page: the browser's request to it is what the tests observe. In the app:
// `/oauth/authorize` sends the browser to the app's consent page,
// `/app/consent/ID`, and Connected apps is in Your agents (`/app/me/agents`).

/** The request the browser makes to the app's callback, once `act` runs; the page is the app's
 * then. */
async function callback(page: Page, app: App, act: () => Promise<void>): Promise<URL> {
  const prefix = `http://127.0.0.1:${app.port}/callback?`;
  const request = page.waitForRequest((r: Request) => r.url().startsWith(prefix));
  await act();
  const url = new URL((await request).url());
  await page.waitForURL((u) => u.href.startsWith(prefix));
  await expect(page.locator('p')).toHaveText('back in the app');
  return url;
}

/** Whether `url` is the app's consent page of a request. */
function isConsent(url: URL): boolean {
  return url.origin === new URL(appUrl('', loginUrl())).origin && /^\/app\/consent\/[A-Za-z0-9_-]{43}$/.test(url.pathname) && url.search === '';
}

/** Opens an authorization request of the app as the page's signed-in user: the consent page. */
async function consentView(page: Page, app: App, state: string): Promise<void> {
  await page.goto(authorizeUrl(app, state));
  await expect(page).toHaveURL(isConsent);
  await expect(page.getByTestId('app-consent-request')).toBeVisible();
}

/** Your agents' row of a connected app, by its name. */
function appRow(page: Page, app: App) {
  return page.getByTestId('app-mine-apps-table').locator('tr').filter({ has: page.locator('[data-testid^="app-mine-app-g-"]', { hasText: app.name }) });
}

test('a consent request shows the app and returns a code after sign-in', async ({ page }) => {
  const app = await registerApp();
  const state = randomBytes(8).toString('hex');
  // Signed out: the request leads to the sign-in view, which keeps the way back to it.
  await page.goto(authorizeUrl(app, state));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.getByTestId('app-consent-request')).toHaveCount(0);
  const back = new URL(page.url()).searchParams.get('return_to') ?? '';
  expect(back).toMatch(/^\/app\/consent\/[A-Za-z0-9_-]{43}$/);
  // Signing in comes back to the same request.
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, 'alice@example.test');
  await expect(page).toHaveURL(appUrl(back.slice('/app/'.length), loginUrl()));
  await expect(page.getByTestId('app-consent-request')).toBeVisible();
  await expect(page.locator('main h1')).toHaveText('Allow an app');
  await expectTitle(page, 'Allow an app · Salsa');
  // Only the user's menu and the consent page.
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  await expect(page.getByTestId('salsa-targets-list')).toHaveCount(0);
  await expect(page.getByTestId('app-recordings')).toHaveCount(0);
  await expect(page.getByTestId('app-mine-apps')).toHaveCount(0);
  await expect(page.getByTestId('app-consent-wants')).toHaveText(`${app.name} wants to use Salsa as alice@example.test.`);
  await expect(page.getByTestId('app-consent-client-id')).toHaveText(app.clientId);
  await expect(page.getByTestId('app-consent-kind')).toHaveText('Registered by an admin');
  await expect(page.getByTestId('app-consent-redirect')).toHaveText(`127.0.0.1:${app.port}`);
  await expect(page.getByTestId('app-consent-loopback')).toBeVisible();
  await expect(page.getByTestId('app-consent-loopback')).toHaveText(
    'This app runs on this computer, so Salsa can’t confirm which app is asking. Allow it only if you just started this yourself.',
  );
  const targets = page.getByTestId('app-consent-target');
  await expect(targets).toHaveCount(1);
  await expect(page.getByTestId('app-consent-targets').locator('label')).toHaveText(['dev-ssh']);
  await expect(page.getByTestId('app-consent-error')).toHaveCount(0);

  // Allow: the browser goes to the redirect URI with code, state and iss, in that order.
  const url = await callback(page, app, () => page.getByTestId('app-consent-allow').click());
  expect([...url.searchParams.keys()]).toEqual(['code', 'state', 'iss']);
  expect(url.searchParams.get('code')).toMatch(/^[A-Za-z0-9_-]{43}$/);
  expect(url.searchParams.get('state')).toBe(state);
  expect(url.searchParams.get('iss')).toBe(new URL(appUrl('', loginUrl())).origin);
  app.server.close();
});

test('denying a consent request returns access_denied', async ({ browser }) => {
  const app = await registerApp();
  const page = await appSignedIn(browser, 'alice@example.test');
  const state = randomBytes(8).toString('hex');
  await consentView(page, app, state);
  const consentUrl = page.url();
  const url = await callback(page, app, () => page.getByTestId('app-consent-deny').click());
  expect([...url.searchParams.keys()]).toEqual(['error', 'error_description', 'state', 'iss']);
  expect(url.searchParams.get('error')).toBe('access_denied');
  expect(url.searchParams.get('state')).toBe(state);
  expect(url.searchParams.get('iss')).toBe(new URL(appUrl('', loginUrl())).origin);
  // The request is decided: opening it again is an error, as an alert, with nothing to decide.
  await page.goto(consentUrl);
  const gone = page.getByTestId('app-consent-gone');
  await expect(gone).toBeVisible();
  await expect(gone).toHaveAttribute('role', 'alert');
  await expect(gone).toContainText('expired or was already answered');
  await expect(page.getByTestId('app-consent-allow')).toHaveCount(0);
  // The contract's `authorization_request_get` refuses it: a decided request is 404, as an unknown
  // or expired one (the old page's route named it `authorization_expired`).
  const id = new URL(consentUrl).pathname.split('/').at(-1)!;
  const answer = await page.evaluate(async (path) => {
    const r = await fetch(path);
    return { status: r.status, code: ((await r.json()) as { code: string }).code };
  }, `/api/v1/me/authorization-requests/${id}`);
  expect(answer).toEqual({ status: 404, code: 'not_found' });
  await page.context().close();
  app.server.close();
});

test('connected apps lists a grant and revokes it', async ({ browser }) => {
  const app = await registerApp();
  const page = await appSignedIn(browser, 'alice@example.test');
  await consentView(page, app, 'connected');
  await callback(page, app, () => page.getByTestId('app-consent-allow').click());

  await page.goto(appUrl('me/agents', loginUrl()));
  const section = page.getByTestId('app-mine-apps');
  await expect(section).toBeVisible();
  await expect(section).toHaveAccessibleName('Connected apps');
  const row = appRow(page, app);
  await expect(row).toHaveCount(1);
  const name = row.locator('[data-testid^="app-mine-app-g-"]');
  await expect(name).toHaveAttribute('data-testid', /^app-mine-app-g-[0-9a-f]{24}$/);
  const grant = (await name.getAttribute('data-testid'))!.replace('app-mine-app-', '');
  // Its name with its ID under it, its targets (all of the person's), and last used never.
  const cells = await row.locator('th, td').allTextContents();
  await expect(name).toHaveText(app.name);
  await expect(row.locator('th code')).toHaveText(app.clientId);
  expect(cells[1]).toBe('All of yours');
  expect(cells[2]).toBe('Never');
  await page.getByTestId(`app-mine-revoke-${grant}`).click();
  await page.getByTestId('app-mine-revoke-confirm').click();
  await expect(row).toHaveCount(0);
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Revoked ${app.name}.`);
  await page.context().close();
  app.server.close();
});

// An app allowed in another tab, as a person allows Claude Code
// from the URL it prints, shows in Connected apps without a reload, once the view's poll sees it.
test('connected apps follows a consent given in another tab', async ({ browser }) => {
  const app = await registerApp();
  const page = await appSignedIn(browser, 'alice@example.test', 'me/agents');
  await expect(page.getByTestId('app-mine-apps')).toBeVisible();
  const row = page.locator('[data-testid^="app-mine-app-g-"]').filter({ hasText: app.name });
  await expect(row).toHaveCount(0);

  const tab = await page.context().newPage();
  await consentView(tab, app, 'other-tab');
  await callback(tab, app, () => tab.getByTestId('app-consent-allow').click());
  await expect(row).toHaveCount(1, { timeout: 15_000 });
  await page.context().close();
  app.server.close();
});
