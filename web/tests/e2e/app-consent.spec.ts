// The app's consent page, on the login server: the app's
// counterpart of the old page's consent view (oauth.spec.ts, and connectors.spec.ts's narrowing).
// `/oauth/authorize` sends the browser to `/app/consent/ID`. Signed out, the person signs in and
// comes back to the same request; they see the app, its client ID, where its identity comes from,
// where it returns and the loopback warning, and their targets; Allow gives the app its code (and
// the app shows in Your agents), Deny gives it access_denied, and a narrowed grant starts narrowed
// the next time. An unknown app is refused on the page, and nothing goes back to it.
//
// Each test registers a client of its own (`salsa client add`): the suite runs three times over on
// two workers against one server. Its loopback redirect is a server of the test's.

import { randomBytes } from 'node:crypto';

import { type Page, type Request, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, expectTitle, idpSignIn } from './app-helpers.ts';
import { type App, authorizeUrl, loginUrl, registerApp } from './helpers.ts';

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

/** The box of `target` on the consent page. */
function box(page: Page, target: string) {
  return page.locator(`[data-testid="app-consent-target"][data-value="${target}"]`);
}

/** Opens a new authorization request of `app` as the page's signed-in user: the consent page. */
async function consentPage(page: Page, app: App, state: string): Promise<void> {
  await page.goto(authorizeUrl(app, state));
  await expect(page).toHaveURL(new RegExp(`^${loginUrl()}/app/consent/[A-Za-z0-9_-]{43}$`));
  await expect(page.getByTestId('app-consent-request')).toBeVisible();
}

test('signed out, a person signs in, comes back to the request, allows it, and the app shows in Your agents @app', async ({ browser }) => {
  const app = await registerApp('e2e-consent', 'Consent App');
  const state = randomBytes(8).toString('hex');
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  // Signed out: the app's link leads to sign-in, whose way back is the same request.
  await page.goto(authorizeUrl(app, state));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  const signIn = new URL(page.url());
  const back = signIn.searchParams.get('return_to') ?? '';
  expect(signIn.pathname).toBe('/app/sign-in');
  expect(back).toMatch(/^\/app\/consent\/[A-Za-z0-9_-]{43}$/);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, 'alice@example.test');
  await expect(page).toHaveURL(`${loginUrl()}${back}`);
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');

  // The request: the app, its id, its identity, where it returns and the loopback warning.
  await expectTitle(page, 'Authorize an app · Salsa');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Authorize an app');
  await expect(page.getByTestId('app-consent-wants')).toHaveText(`${app.name} wants to use Salsa as alice@example.test.`);
  await expect(page.getByTestId('app-consent-client-id')).toHaveText(app.clientId);
  await expect(page.getByTestId('app-consent-kind')).toHaveText('Registered by your administrator');
  await expect(page.getByTestId('app-consent-redirect')).toHaveText(`127.0.0.1:${app.port}`);
  await expect(page.getByTestId('app-consent-loopback')).toHaveText(
    "This app finishes on this computer (localhost). Salsa can't confirm which app is asking: allow it only if you just started this sign-in.",
  );
  // alice's one target, checked.
  await expect(page.getByTestId('app-consent-target')).toHaveCount(1);
  await expect(box(page, 'dev-ssh')).toBeChecked();

  // Allow: the browser goes to the redirect URI with code, state and iss, in that order.
  const url = await callback(page, app, () => page.getByTestId('app-consent-allow').click());
  expect([...url.searchParams.keys()]).toEqual(['code', 'state', 'iss']);
  expect(url.searchParams.get('code')).toMatch(/^[A-Za-z0-9_-]{43}$/);
  expect(url.searchParams.get('state')).toBe(state);
  expect(url.searchParams.get('iss')).toBe(loginUrl());

  // The app is alice's now: Your agents lists it.
  await page.goto(appUrl('me/agents', loginUrl()));
  const row = page.locator('[data-testid^="app-mine-app-g-"]').filter({ hasText: app.name });
  await expect(row).toHaveCount(1);
  await expect(page.getByTestId('app-mine-apps-table')).toContainText(app.clientId);
  await context.close();
  app.server.close();
});

test('denying returns access_denied, and the decided request is gone @app', async ({ browser }) => {
  const app = await registerApp('e2e-consent-deny', 'Deny App');
  const page = await appSignedIn(browser, 'alice@example.test');
  const state = randomBytes(8).toString('hex');
  await consentPage(page, app, state);
  const consentUrl = page.url();
  const url = await callback(page, app, () => page.getByTestId('app-consent-deny').click());
  expect([...url.searchParams.keys()]).toEqual(['error', 'error_description', 'state', 'iss']);
  expect(url.searchParams.get('error')).toBe('access_denied');
  expect(url.searchParams.get('state')).toBe(state);
  expect(url.searchParams.get('iss')).toBe(loginUrl());
  // Opening it again says it is gone, and offers nothing to decide.
  await page.goto(consentUrl);
  await expect(page.getByTestId('app-consent-gone')).toHaveText(
    'This authorization request is unknown, expired or already decided. Start again from the app.',
  );
  await expect(page.getByTestId('app-consent-gone')).toHaveAttribute('role', 'alert');
  await expect(page.getByTestId('app-consent-allow')).toHaveCount(0);
  await page.context().close();
  app.server.close();
});

test("consent can narrow an app's targets on the app's page, and the next request starts narrowed @app", async ({ browser }) => {
  const app = await registerApp('e2e-consent-narrow', 'Narrow App');
  const page = await appSignedIn(browser, 'dave@example.test');
  await consentPage(page, app, 'narrow');
  // Both of dave's targets, checked.
  await expect(page.getByTestId('app-consent-target')).toHaveCount(2);
  await expect(box(page, 'dev-ssh')).toBeChecked();
  await expect(box(page, 'lab-ssh')).toBeChecked();
  // None checked: Allow says so, and sends nothing.
  await box(page, 'dev-ssh').uncheck();
  await box(page, 'lab-ssh').uncheck();
  await page.getByTestId('app-consent-allow').click();
  await expect(page.getByTestId('app-consent-targets')).toContainText('Check at least one target, or deny the app.');
  await expect(page.getByTestId('app-consent-targets')).toHaveAttribute('aria-invalid', 'true');
  await expect(page).toHaveURL(/\/app\/consent\//);
  await box(page, 'dev-ssh').check();
  await expect(page.getByTestId('app-consent-targets')).not.toHaveAttribute('aria-invalid', 'true');

  // Allow, narrowed to dev-ssh: a code.
  const url = await callback(page, app, () => page.getByTestId('app-consent-allow').click());
  expect(url.searchParams.get('code')).toMatch(/^[A-Za-z0-9_-]{43}$/);

  // Your agents shows the narrowing.
  await page.goto(appUrl('me/agents', loginUrl()));
  const table = page.getByTestId('app-mine-apps-table');
  const row = table.locator('tr').filter({ hasText: app.clientId });
  await expect(row).toHaveCount(1);
  await expect(row).toContainText('dev-ssh');
  await expect(row).not.toContainText('lab-ssh');

  // The same authorization again (a loopback app's consent isn't remembered) starts narrowed.
  await consentPage(page, app, 'narrow');
  await expect(box(page, 'dev-ssh')).toBeChecked();
  await expect(box(page, 'lab-ssh')).not.toBeChecked();
  await page.context().close();
  app.server.close();
});

test("an unknown app is refused on the page, and nothing goes back to it @app", async ({ browser }) => {
  const app = await registerApp('e2e-consent-refused', 'Refused App');
  const page = await appSignedIn(browser, 'alice@example.test');
  const unknown: App = { ...app, clientId: `${app.clientId}-nope` };
  let called = false;
  page.on('request', (r) => {
    if (r.url().startsWith(`http://127.0.0.1:${app.port}/`)) called = true;
  });
  await page.goto(authorizeUrl(unknown, 'refused'));
  await expect(page.getByTestId('app-consent-refused')).toHaveText(
    `This app can't be used: the app's client_id can't be used (unknown): no app is registered as ${unknown.clientId}`,
  );
  await expect(page.getByTestId('app-consent-refused')).toHaveAttribute('role', 'alert');
  await expect(page.getByTestId('app-consent-allow')).toHaveCount(0);
  expect(called).toBe(false);
  await page.context().close();
  app.server.close();
});
