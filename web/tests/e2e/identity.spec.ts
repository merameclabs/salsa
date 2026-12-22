// Login mode: signing in through the test IdP (Dex), roles, signing out, and the web
// hardening a browser enforces: Sec-Fetch-Site, frame-ancestors and Trusted Types. global-setup.ts
// starts the login-mode server (SALSA_LOGIN_URL) with dev-ssh (role ops) and lab-ssh (role lab),
// and grants alice ops and bob lab. Each test signs in in its own browser context. In the app:
// sign-in is `/app/sign-in`, the user bar is the user's menu, the
// target list is home's, and the old page's `/api/session` and `/api/targets` are the contract's
// `me` and `target_list`.

import { readFileSync } from 'node:fs';
import { type Server, createServer } from 'node:https';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import {
  PROMPT,
  appSignIn,
  appSignOut,
  appSignedIn,
  appUrl,
  homeTargets,
  idpSignIn,
  panel,
  panelOpen,
  screenText,
  typeLine,
} from './app-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

/**
 * A page of another origin, served by the test on 127.0.0.1 with the dev server's certificate
 * (for localhost and 127.0.0.1), so that the browser treats it as the loopback address space it
 * is: its port, and a function that stops it.
 */
async function serveOther(html: string): Promise<{ port: number; server: Server }> {
  const state = process.env['SALSA_E2E_STATE'];
  if (!state) throw new Error('SALSA_E2E_STATE is unset: global-setup.ts starts the dev server');
  const server = createServer(
    {
      cert: readFileSync(path.join(state, 'tls', 'cert.pem')),
      key: readFileSync(path.join(state, 'tls', 'key.pem')),
    },
    (_req, res) => {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
      res.end(html);
    },
  );
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  return { port: typeof address === 'object' && address !== null ? address.port : 0, server };
}

/** `GET path` from the page itself: a same-origin fetch, with its cookies. */
function status(page: Page, path: string): Promise<number> {
  return page.evaluate(async (p) => (await fetch(p)).status, path);
}

/** The user's menu has Sign out (opened, then closed again). */
async function canSignOut(page: Page): Promise<void> {
  await page.getByTestId('app-user-menu').click();
  await expect(page.getByTestId('app-menu-sign-out')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('app-menu-sign-out')).toBeHidden();
}

test('signs in through the identity provider and opens a permitted target', async ({ page }) => {
  await page.goto(appUrl('', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.getByTestId('app-sign-in-oidc')).toHaveText('Sign in with your identity provider');
  await expect(page.getByTestId('salsa-targets-list')).toHaveCount(0);
  await page.getByTestId('app-sign-in-oidc').click();
  await expect(page).toHaveURL(/^https:\/\/127\.0\.0\.1:\d+\/dex\/auth\/local\/login/);
  await idpSignIn(page, 'alice@example.test');
  await expect(page).toHaveURL(appUrl('', loginUrl()));
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  await canSignOut(page);
  await expect(page.getByTestId('app-sign-in')).toHaveCount(0);
  expect(await homeTargets(page)).toEqual(['dev-ssh']);

  await page.getByTestId('salsa-target-dev-ssh').click();
  await panelOpen(panel(page, 'dev-ssh'));
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await typeLine(page, 'echo signed-in-$((40+2))');
  await expect.poll(() => screenText(page)).toContain('signed-in-42');
});

test('shows each user only the targets their roles allow', async ({ browser }) => {
  const alice = await appSignedIn(browser, 'alice@example.test');
  expect(await homeTargets(alice)).toEqual(['dev-ssh']);
  await expect(alice.getByTestId('salsa-targets-empty')).toHaveCount(0);
  const bob = await appSignedIn(browser, 'bob@example.test');
  expect(await homeTargets(bob)).toEqual(['lab-ssh']);
  const carol = await appSignedIn(browser, 'carol@example.test');
  expect(await homeTargets(carol)).toEqual([]);
  await expect(carol.getByTestId('salsa-targets-empty')).toBeVisible();
  for (const page of [alice, bob, carol]) await page.context().close();
});

test('signs out and back in', async ({ page }) => {
  await appSignIn(page, 'alice@example.test');
  expect(await status(page, '/api/v1/me')).toBe(200);
  await appSignOut(page);
  await expect(page.getByTestId('app-sign-in-oidc')).toBeVisible();
  expect(await status(page, '/api/v1/me')).toBe(401);
  await appSignIn(page, 'alice@example.test');
  expect(await homeTargets(page)).toEqual(['dev-ssh']);
});

test('shows why a sign-in failed', async ({ page }) => {
  await page.goto(appUrl('sign-in?login_error=login_denied', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.getByTestId('app-sign-in-error')).toBeVisible();
  await expect(page.getByTestId('app-sign-in-error')).toContainText('refused');
  await expect(page.getByTestId('app-sign-in-error')).toHaveAttribute('role', 'alert');
  // The app's route keeps the code: the sign-in view, and nothing else.
  await expect(page).toHaveURL(appUrl('sign-in?login_error=login_denied', loginUrl()));
  // An unknown code is named, never given a known code's reason.
  await page.goto(appUrl('sign-in?login_error=made_up', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.getByTestId('app-sign-in-error')).toHaveText('The sign-in failed (made_up). Try again, or ask your administrator.');
});

test("a same-site page can't use the session", async ({ page }) => {
  await appSignIn(page, 'alice@example.test');
  const login = new URL(appUrl('', loginUrl()));
  // Another port on localhost: the same site, another origin.
  const { port, server } = await serveOther('<!doctype html><title>other</title><p>other</p>');
  const other = `https://localhost:${port}`;
  const evil = await page.context().newPage();
  await evil.goto(`${other}/`);

  // A credentialed fetch: the browser sends the cookie (SameSite=Strict lets same-site requests
  // through), and the server refuses it by Sec-Fetch-Site.
  const targets = evil.waitForResponse(`${loginUrl()}/api/v1/targets`);
  await evil.evaluate(async (url) => {
    await fetch(url, { credentials: 'include', mode: 'no-cors' }).catch(() => undefined);
  }, `${loginUrl()}/api/v1/targets`);
  expect((await targets).status()).toBe(403);

  // A form POST to sign the user out.
  const logout = evil.waitForResponse(`${loginUrl()}/auth/logout`);
  await evil.evaluate((url) => {
    const form = document.createElement('form');
    form.method = 'POST';
    form.action = url;
    document.body.append(form);
    form.submit();
  }, `${loginUrl()}/auth/logout`);
  expect((await logout).status()).toBe(403);
  await evil.waitForURL(`${loginUrl()}/auth/logout`);

  // A WebSocket to /swp: its Origin is another origin's.
  await evil.goto(`${other}/`);
  const opened = await evil.evaluate(
    (url) =>
      new Promise<string>((resolve) => {
        const ws = new WebSocket(url);
        ws.onopen = () => resolve('open');
        ws.onerror = () => resolve('error');
        ws.onclose = () => resolve('closed');
      }),
    `wss://${login.host}/swp`,
  );
  expect(opened).not.toBe('open');

  // The user is still signed in.
  expect(await status(page, '/api/v1/me')).toBe(200);
  await page.reload();
  await expect(page.getByTestId('app-user-menu')).toHaveText('alice@example.test');
  server.close();
});

test("a cross-site page can't frame Salsa", async ({ page }) => {
  const refusals: string[] = [];
  page.on('console', (m) => {
    if (/frame-ancestors|refused to frame/i.test(m.text())) refusals.push(m.text());
  });
  // A page on 127.0.0.1: another site than localhost.
  const { port, server } = await serveOther(
    `<!doctype html><title>framer</title><iframe src="${appUrl('', loginUrl())}" width="600" height="400"></iframe>`,
  );
  await page.goto(`https://127.0.0.1:${port}/`);
  const frame = await (await page.locator('iframe').elementHandle())?.contentFrame();
  expect(frame).toBeTruthy();
  await expect.poll(() => refusals.length).toBeGreaterThan(0);
  await expect(frame!.locator('[data-testid="app-shell"]')).toHaveCount(0);
  server.close();
});

test('trusted types block HTML injection, and the app raises no CSP violations', async ({ page }) => {
  const problems: string[] = [];
  const policyWords = /content security policy|trusted ?type|TrustedHTML|TrustedScript/i;
  page.on('console', (m) => {
    if (m.type() === 'error' && policyWords.test(m.text())) problems.push(`console: ${m.text()}`);
  });
  page.on('pageerror', (e) => {
    if (policyWords.test(e.message)) problems.push(`page error: ${e.message}`);
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      console.error(`Content Security Policy violation: ${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  await appSignIn(page, 'alice@example.test');
  await page.getByTestId('salsa-target-dev-ssh').click();
  await panelOpen(panel(page, 'dev-ssh'));
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await typeLine(page, 'echo tt-$((6*7))');
  await expect.poll(() => screenText(page)).toContain('tt-42');
  expect(problems).toEqual([]);

  // HTML injection throws: the page has no policy that makes TrustedHTML.
  const thrown = await page.evaluate(() => {
    try {
      const div = document.createElement('div');
      document.body.append(div);
      div.innerHTML = '<b>x</b>';
      return 'nothing';
    } catch (e) {
      return (e as Error).constructor.name;
    }
  });
  expect(thrown).toBe('TypeError');
});

test('dev mode needs no sign-in', async ({ page }) => {
  await page.goto(appUrl('', salsaUrl()));
  await expect(page.getByTestId('app-user-menu')).toHaveText('dev (dev mode)');
  await page.getByTestId('app-user-menu').click();
  await expect(page.getByTestId('app-menu-preferences')).toBeVisible();
  await expect(page.getByTestId('app-menu-sign-out')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('app-sign-in')).toHaveCount(0);
  // Idle: no session, so no connection.
  await expect(page.locator('salsa-terminal, salsa-desktop')).toHaveCount(0);
  await expect(page.getByTestId('salsa-target-dev-ssh')).toBeVisible();
});
