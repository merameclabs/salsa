// The app's consent page: axe-core's WCAG 2.0, 2.1
// and 2.2 A and AA rules and its best-practice rules find nothing, in either theme, on the login
// server: a request with its loopback warning and dave's two targets, the same with Allow's
// error (no target checked), an unknown app's refusal, and a decided request. As in
// app-a11y.spec.ts, axe's context bypasses the CSP.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appSignedIn, axeViolations, withTheme } from './app-helpers.ts';
import { type App, authorizeUrl, registerApp } from './helpers.ts';

const THEMES = ['light', 'dark'] as const;

test('no axe violation on the consent page, in either theme @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const app = await registerApp('e2e-consent-a11y', 'A11y App');
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(p)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of THEMES) {
    const p = await appSignedIn(browser, 'dave@example.test', '', { bypassCSP: true });
    await withTheme(p, theme);
    await p.goto(authorizeUrl(app, theme));
    await expect(p.getByTestId('app-consent-loopback')).toBeVisible();
    await check(p, 'A request', theme);
    for (const target of ['dev-ssh', 'lab-ssh']) await p.locator(`[data-testid="app-consent-target"][data-value="${target}"]`).uncheck();
    await p.getByTestId('app-consent-allow').click();
    await expect(p.getByTestId('app-consent-targets')).toHaveAttribute('aria-invalid', 'true');
    await check(p, 'A request, no target checked', theme);
    const consentUrl = p.url();
    const prefix = `http://127.0.0.1:${app.port}/callback?`;
    await p.getByTestId('app-consent-deny').click();
    // The browser is at the app's callback before the request is opened again.
    await p.waitForURL((u) => u.href.startsWith(prefix));
    await p.goto(consentUrl);
    await expect(p.getByTestId('app-consent-gone')).toBeVisible();
    await check(p, 'A decided request', theme);
    const unknown: App = { ...app, clientId: `${app.clientId}-nope` };
    await p.goto(authorizeUrl(unknown, theme));
    await expect(p.getByTestId('app-consent-refused')).toBeVisible();
    await check(p, 'An unknown app', theme);
    await p.context().close();
  }
  app.server.close();
  expect(found).toEqual([]);
});
