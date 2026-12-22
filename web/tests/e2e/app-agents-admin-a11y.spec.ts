// Agents' access for admins: axe-core's WCAG 2.0, 2.1 and 2.2 A and AA
// rules and its best-practice rules find nothing on the hosted clients, connector tokens and
// settings views, in either theme, on the login server (--dev has no people's agents): hosted
// clients with a client a person allowed, its agent killed, and each dialog open (the
// pre-registration's with its errors); every person's connector tokens with one killed, and the
// revoke dialog; and the settings. Each theme's client and token are its own, removed at the end.
// As in app-a11y.spec.ts, axe's context bypasses the CSP.

import { randomBytes } from 'node:crypto';
import { type Server, createServer } from 'node:http';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appSignedIn, appUrl, axeViolations, withTheme } from './app-helpers.ts';
import { type App, authorizeUrl, loginUrl } from './helpers.ts';

const THEMES = ['light', 'dark'] as const;

function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

function callbackServer(): Promise<{ port: number; server: Server }> {
  return new Promise((resolve, reject) => {
    const server = createServer((_req, res) => {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
      res.end('<!doctype html><title>app</title><p>back in the app</p>');
    });
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      resolve({ port: typeof address === 'object' && address !== null ? address.port : 0, server });
    });
  });
}

test('no axe violation in the hosted clients, connector tokens and settings, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(p)) found.push(`${what} (${theme}): ${v}`);
  };
  const dave = await appSignedIn(browser, 'dave@example.test');
  for (const theme of THEMES) {
    const suffix = `${theme}-${randomBytes(4).toString('hex')}`;
    const clientId = `a11y-${suffix}`;
    const p = await appSignedIn(browser, 'frank@example.test', 'admin/clients', { bypassCSP: true });
    await withTheme(p, theme);
    await p.reload();
    await expect(p.getByTestId('app-clients-add')).toBeVisible();

    // A client, pre-registered through the dialog (its errors first), and allowed by dave.
    await p.getByTestId('app-clients-add').click();
    await p.getByTestId('app-clients-add-save').click();
    await expect(p.getByTestId('app-clients-add-dialog')).toContainText('Give one redirect URI or more');
    await check(p, 'Pre-register a client, with errors', theme);
    await p.getByTestId('app-clients-add-client').fill(clientId);
    await p.getByTestId('app-clients-add-uris').fill('http://127.0.0.1/callback');
    await p.getByTestId('app-clients-add-save').click();
    await expect(p.getByTestId(`app-clients-client-${part(clientId)}`)).toBeVisible();
    const app: App = { clientId, name: clientId, ...(await callbackServer()) };
    await dave.goto(authorizeUrl(app, 'a11y'));
    const back = dave.waitForRequest((r) => r.url().startsWith(`http://127.0.0.1:${app.port}/callback?`));
    await dave.getByTestId('app-consent-allow').click();
    await back;
    await p.reload();
    await expect(p.getByTestId(`app-clients-people-${part(clientId)}`)).toHaveText('1 person');
    await check(p, 'Hosted clients', theme);
    const kill = p.getByTestId('app-clients-grants-table').getByRole('button', { name: `Kill ${clientId} for dave@example.test` });
    await kill.click();
    await expect(p.getByTestId('app-clients-grants-table').getByRole('button', { name: `Lift the kill of ${clientId} for dave@example.test` })).toBeFocused();
    await check(p, "Hosted clients, a person's agent killed", theme);
    await p.getByTestId(`app-clients-remove-${part(clientId)}`).click();
    await expect(p.getByTestId('app-clients-remove-dialog')).toBeVisible();
    await check(p, 'Hosted clients, removing', theme);
    await p.getByTestId('app-clients-remove-confirm').click();
    await expect(p.getByTestId(`app-clients-client-${part(clientId)}`)).toHaveCount(0);
    app.server.close();

    // A token of dave's, killed, and the revoke dialog.
    await dave.goto(appUrl('', loginUrl()));
    const made = await dave.evaluate(async (n) => {
      const r = await fetch('/api/v1/me/connector-tokens', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ name: n, tools: ['shell_run'], targets: ['dev-ssh'], ttl_s: 3600 }),
      });
      return (await r.json()) as { id: string; agent: string };
    }, `a11y-${suffix}`);
    await p.getByTestId('app-agents-nav-tokens').click();
    await expect(p.getByTestId(`app-tokens-token-${made.id}`)).toBeVisible();
    await check(p, 'Connector tokens', theme);
    await p.getByTestId(`app-tokens-kill-${part(made.agent)}`).click();
    await expect(p.getByTestId(`app-tokens-lift-${part(made.agent)}`)).toBeFocused();
    await check(p, 'Connector tokens, one killed', theme);
    await p.getByTestId(`app-tokens-revoke-${made.id}`).click();
    await expect(p.getByTestId('app-tokens-revoke-dialog')).toBeVisible();
    await check(p, 'Connector tokens, revoking', theme);
    await p.getByTestId('app-tokens-revoke-confirm').click();
    await expect(p.getByTestId(`app-tokens-token-${made.id}`)).toHaveCount(0);

    // The settings.
    await p.getByTestId('app-agents-nav-settings').click();
    await expect(p.getByTestId('app-settings-limits')).toBeVisible();
    await check(p, 'Settings', theme);
    await p.context().close();
  }
  await dave.context().close();
  expect(found).toEqual([]);
});
