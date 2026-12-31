// Agents' access for admins in the app, on the login server. As frank
// (an admin): a hosted client pre-registered in the app (a bad client ID refused first), allowed by
// dave on the consent page, listed with one person, dave's agent of it killed and lifted (by the
// keyboard), and the client removed with dave's consent; every person's connector tokens, dave's
// listed with his email, killed, lifted and revoked, its next call at /mcp refused; the settings,
// the budgets with their defaults and ranges and the rest, the IdP's client secret never in the
// page. Each change is audited as frank. Someone who isn't an admin gets the forbidden state.
//
// The suite runs three times over on several workers against one server, whose lists are shared:
// every name has a random suffix, and each test finds its own rows by their ids.

import { readFileSync } from 'node:fs';
import { type Server, createServer } from 'node:http';
import path from 'node:path';
import { randomBytes } from 'node:crypto';

import { type Page, type Request, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, auditEntries, expectTitle, meOf } from './app-helpers.ts';
import { type App, authorizeUrl, loginUrl } from './helpers.ts';

const MCP_VERSION = '2026-07-28';

function env(name: string): string {
  const value = process.env[name];
  if (value === undefined || value === '') throw new Error(`${name} isn't set: run through playwright's global setup`);
  return value;
}

/** A test id's part for an id, as the views make it. */
function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

/** The audit's entries by `actor` about `subject`, as their actions. */
function actions(actor: string, subject: string): string[] {
  return auditEntries(env('SALSA_E2E_LOGIN_STATE'))
    .filter((e) => e.actor === actor && e.subject === subject)
    .map((e) => e.action);
}

/** An app's loopback callback: an HTTP server on 127.0.0.1 that answers every request. */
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

/** A JSON-RPC call at /mcp with `Authorization: Bearer TOKEN`: its HTTP status and body. */
async function mcp(page: Page, token: string, method: string, params: Record<string, unknown>): Promise<{ status: number; body: any }> {
  const headers: Record<string, string> = {
    authorization: `Bearer ${token}`,
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    'mcp-protocol-version': MCP_VERSION,
    'mcp-method': method,
  };
  if (typeof params['name'] === 'string') headers['mcp-name'] = params['name'];
  const response = await page.request.post(`${loginUrl()}/mcp`, {
    headers,
    data: {
      jsonrpc: '2.0',
      id: 1,
      method,
      params: {
        ...params,
        _meta: {
          'io.modelcontextprotocol/protocolVersion': MCP_VERSION,
          'io.modelcontextprotocol/clientCapabilities': {},
          'salsa/structuredContent': true,
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-admin-views', version: '1' },
        },
      },
    },
  });
  return { status: response.status(), body: response.status() === 200 ? await response.json() : null };
}

/** The browser's request to the app's callback, once `act` runs. */
async function callback(page: Page, app: App, act: () => Promise<void>): Promise<URL> {
  const prefix = `http://127.0.0.1:${app.port}/callback?`;
  const request = page.waitForRequest((r: Request) => r.url().startsWith(prefix));
  await act();
  return new URL((await request).url());
}

test('an admin pre-registers a hosted client, kills and lifts a person’s agent of it, and removes it with their consent @app', async ({ browser }) => {
  const suffix = randomBytes(4).toString('hex');
  const clientId = `e2e-admin-${suffix}`;
  const name = `Admin App ${suffix}`;
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/agents');
  const frankId = (await meOf(frank)).id;

  // Hosted clients, from the Agents area's sub-navigation.
  await frank.getByTestId('app-agents-nav-clients').click();
  await expect(frank).toHaveURL(/\/app\/admin\/clients$/);
  await expectTitle(frank, 'Apps · Salsa');
  await expect(frank.getByTestId('app-agents-nav-clients')).toHaveAttribute('aria-current', 'page');

  // The dialog: its client ID focused; a bad one and no redirect URI are told, nothing is made.
  await frank.getByTestId('app-clients-add').click();
  const dialog = frank.getByTestId('app-clients-add-dialog');
  await expect(dialog).toBeVisible();
  await expect(frank.getByTestId('app-clients-add-client')).toBeFocused();
  await frank.getByTestId('app-clients-add-client').fill('Not_An_Id');
  await frank.getByTestId('app-clients-add-save').click();
  await expect(dialog).toContainText('Use lowercase letters, digits and hyphens');
  await expect(dialog).toContainText('Give one redirect URI or more');
  // A redirect URI the server refuses is told in its words.
  await frank.getByTestId('app-clients-add-client').fill(clientId);
  await frank.getByTestId('app-clients-add-name').fill(name);
  await frank.getByTestId('app-clients-add-uris').fill('http://example.com/callback');
  await frank.getByTestId('app-clients-add-save').click();
  await expect(dialog).toContainText('http://example.com/callback');
  await frank.getByTestId('app-clients-add-uris').fill('http://127.0.0.1/callback');
  await frank.getByTestId('app-clients-add-save').click();
  await expect(dialog).toBeHidden();
  await expect(frank.getByTestId('app-clients-status')).toHaveText(`Pre-registered ${name}.`);
  await expect(frank.getByTestId(`app-clients-people-${part(clientId)}`)).toHaveText('0 people');
  await expect(frank.getByTestId(`app-clients-remove-${part(clientId)}`)).toBeFocused();

  // dave allows it on the consent page.
  const app: App = { clientId, name, ...(await callbackServer()) };
  const dave = await appSignedIn(browser, 'dave@example.test');
  const daveId = (await meOf(dave)).id;
  await dave.goto(authorizeUrl(app, 'admin-views'));
  await expect(dave.getByTestId('app-consent-request')).toContainText(name);
  await callback(dave, app, () => dave.getByTestId('app-consent-allow').click());

  // frank sees one person, and dave's agent of it.
  await frank.reload();
  await expect(frank.getByTestId(`app-clients-people-${part(clientId)}`)).toHaveText('1 person');
  const listed = await frank.evaluate(async (id) => {
    const r = await fetch('/api/v1/admin/clients?limit=200');
    const all = (await r.json()) as { items: { client_id: string; id: string; grants: { agent: string; who: string }[] }[] };
    return all.items.find((c) => c.client_id === id)!;
  }, clientId);
  const agent = listed.grants[0]!.agent;
  expect(agent).toBe(`${listed.id}/for:${daveId}`);
  const grantRow = frank.getByTestId('app-clients-grants-table').locator('tr').filter({ has: frank.getByTestId(`app-clients-grant-${part(agent)}`) });
  await expect(grantRow).toContainText('dave@example.test');
  await expect(frank.getByTestId(`app-clients-state-${part(agent)}`)).toHaveText('Active');

  // Kill: answered once enforced; Lift takes Kill's place with the focus, and Enter lifts it.
  await frank.getByTestId(`app-clients-kill-${part(agent)}`).click();
  await expect(frank.getByTestId('app-clients-status')).toHaveText(`Killed ${name} for dave@example.test: 0 sessions closed, 0 running commands stopped.`);
  await expect(frank.getByTestId(`app-clients-state-${part(agent)}`)).toHaveText(/^Killed .* by frank@example\.test$/);
  await expect(frank.getByTestId(`app-clients-lift-${part(agent)}`)).toBeFocused();
  // dave sees it killed by frank, and can't lift it.
  await dave.goto(appUrl('me/agents', loginUrl()));
  await expect(dave.getByTestId(`app-mine-state-${part(agent)}`)).toHaveText(/by frank@example\.test/);
  await frank.keyboard.press('Enter');
  await expect(frank.getByTestId('app-clients-status')).toHaveText(`Lifted the kill of ${name} for dave@example.test: its calls are taken again.`);
  await expect(frank.getByTestId(`app-clients-state-${part(agent)}`)).toHaveText('Active');
  await expect(frank.getByTestId(`app-clients-kill-${part(agent)}`)).toBeFocused();

  // Remove: Cancel focused; then the client goes with dave's consent.
  await frank.getByTestId(`app-clients-remove-${part(clientId)}`).click();
  await expect(frank.getByTestId('app-clients-remove-dialog')).toContainText(`Remove ${name}?`);
  await expect(frank.getByTestId('app-clients-remove-cancel')).toBeFocused();
  await frank.getByTestId('app-clients-remove-confirm').click();
  await expect(frank.getByTestId('app-clients-status')).toHaveText(`Removed ${name} and 1 person’s consent.`);
  await expect(frank.getByTestId(`app-clients-client-${part(clientId)}`)).toHaveCount(0);
  await expect(frank.getByTestId(`app-clients-grant-${part(agent)}`)).toHaveCount(0);
  const daveApps = await dave.evaluate(async () => (await (await fetch('/api/v1/me/apps?limit=200')).json()) as { items: { client_id: string }[] });
  expect(daveApps.items.some((a) => a.client_id === clientId)).toBe(false);

  // Each change audited as frank.
  expect(actions(frankId, listed.id)).toEqual(['client.added', 'client.removed']);
  expect(actions(frankId, agent)).toEqual(['agent.killed', 'agent.lifted']);
  await dave.context().close();
  await frank.context().close();
  app.server.close();
});

test("an admin kills, lifts and revokes a person's connector token, which is refused at /mcp once revoked @app", async ({ browser }) => {
  const tokenName = `e2e-admin-${randomBytes(4).toString('hex')}`;
  const dave = await appSignedIn(browser, 'dave@example.test');
  const daveId = (await meOf(dave)).id;
  const made = await dave.evaluate(async (n) => {
    const r = await fetch('/api/v1/me/connector-tokens', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ name: n, tools: ['shell_run'], targets: ['dev-ssh'], ttl_s: 3600 }),
    });
    return (await r.json()) as { id: string; token: string; agent: string };
  }, tokenName);
  expect((await mcp(dave, made.token, 'tools/list', {})).status).toBe(200);

  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/connector-tokens');
  const frankId = (await meOf(frank)).id;
  await expectTitle(frank, 'Connector tokens · Salsa');
  const row = frank.getByTestId('app-tokens-table').locator('tr').filter({ has: frank.getByTestId(`app-tokens-token-${made.id}`) });
  await expect(row).toContainText('dave@example.test');
  await expect(row).toContainText('shell_run');
  await expect(row).toContainText('dev-ssh');
  // Never the token itself.
  expect(await frank.content()).not.toContain(made.token);
  const label = `${tokenName} of dave@example.test`;

  // Kill: its calls are refused; Lift, by the keyboard, takes them again.
  await frank.getByTestId(`app-tokens-kill-${part(made.agent)}`).click();
  await expect(frank.getByTestId('app-tokens-status')).toHaveText(`Killed ${label}: 0 sessions closed, 0 running commands stopped.`);
  await expect(frank.getByTestId(`app-tokens-state-${part(made.agent)}`)).toHaveText(/^Killed .* by frank@example\.test$/);
  await expect(frank.getByTestId(`app-tokens-lift-${part(made.agent)}`)).toBeFocused();
  const refused = await mcp(dave, made.token, 'tools/call', { name: 'session_open', arguments: { target: 'dev-ssh' } });
  expect(refused.body.result.isError).toBe(true);
  expect(refused.body.result.structuredContent.code).toBe('agent_killed');
  await frank.keyboard.press('Enter');
  await expect(frank.getByTestId(`app-tokens-state-${part(made.agent)}`)).toHaveText('Active');
  await expect(frank.getByTestId(`app-tokens-kill-${part(made.agent)}`)).toBeFocused();

  // Revoke: Cancel focused; then the row goes, and the token's next call is refused.
  await frank.getByTestId(`app-tokens-revoke-${made.id}`).click();
  await expect(frank.getByTestId('app-tokens-revoke-dialog')).toContainText(`Revoke the token ${label}?`);
  await expect(frank.getByTestId('app-tokens-revoke-cancel')).toBeFocused();
  await frank.getByTestId('app-tokens-revoke-confirm').click();
  await expect(frank.getByTestId('app-tokens-status')).toHaveText(`Revoked the token ${label}.`);
  await expect(frank.getByTestId(`app-tokens-token-${made.id}`)).toHaveCount(0);
  expect((await mcp(dave, made.token, 'tools/list', {})).status).toBe(401);

  // The page header's New connector token is frank's own: Your agents, its dialog open, the
  // name focused.
  await frank.getByTestId('app-tokens-new').click();
  await expect(frank).toHaveURL(/\/app\/me\/agents$/);
  await expect(frank.getByTestId('app-mine-new-name')).toBeFocused();
  // frank may use no target: Make the token says why it makes none, never nothing at all.
  await expect(frank.getByTestId('app-mine-new-no-targets')).toHaveText('You can’t use any target yet.');
  await frank.getByTestId('app-mine-new-name').fill('frank-e2e');
  await frank.locator('[data-testid="app-mine-new-tool"][data-value="shell_run"]').check();
  await frank.getByTestId('app-mine-new-create').click();
  await expect(frank.getByTestId('app-mine-new-targets-error')).toHaveText('A token needs a target: ask an admin for a role that lets you use one.');
  await expect(frank.getByTestId('app-mine-new-dialog')).toBeVisible();

  // Audited as frank, not dave.
  expect(actions(frankId, made.id)).toEqual(['connector_token.revoked']);
  expect(actions(frankId, made.agent)).toEqual(['agent.killed', 'agent.lifted']);
  expect(actions(daveId, made.id)).toEqual(['connector_token.created']);
  await dave.context().close();
  await frank.context().close();
});

test("an admin reads the budgets and the server's settings, with no secret in the page @app", async ({ browser }) => {
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/settings');
  await expectTitle(frank, 'Settings · Salsa');
  await expect(frank.getByTestId('app-settings-mode')).toHaveText('Login mode');
  const limits = frank.getByTestId('app-settings-limits');
  await expect(limits.locator('tr').filter({ hasText: 'calls_per_minute' })).toContainText(/1200\s*1200\s*1 to 100000/);
  await expect(frank.getByTestId('app-settings-limits-sessions')).toHaveText('40');
  await expect(frank.getByTestId('app-settings-limits-jobs')).toHaveText('64');
  await expect(frank.getByTestId('app-settings-budget-desktops')).toHaveText(/^\d+$/);
  // The rest of what it started with is folded under the budgets.
  await expect(frank.getByTestId('app-settings-admin-roles')).toBeHidden();
  await frank.getByTestId('app-settings-rest-summary').click();
  await expect(frank.getByTestId('app-settings-admin-roles')).toHaveText('admin');
  await expect(frank.getByTestId('app-settings-dialer-allow_loopback')).toHaveText('Yes');
  await expect(frank.getByTestId('app-settings-oidc-client_id')).not.toHaveText('');
  await expect(frank.getByTestId('app-settings-oidc-client_secret')).toHaveText('Set, never shown');
  // The IdP's client secret, read from the file the server's config names, is nowhere in the page.
  const config = readFileSync(path.join(env('SALSA_E2E_LOGIN_STATE'), 'salsa.toml'), 'utf8');
  const file = JSON.parse(/^client_secret_file = (".*")$/m.exec(config)![1]!) as string;
  const secret = readFileSync(file, 'utf8').split('\n')[0]!.trim();
  expect(secret.length).toBeGreaterThan(0);
  expect(await frank.content()).not.toContain(secret);
  const body = await frank.evaluate(async () => await (await fetch('/api/v1/admin/settings')).text());
  expect(body).not.toContain(secret);
  await frank.context().close();
});

test('someone who is not an admin gets the forbidden state at the hosted clients, tokens and settings @app', async ({ browser }) => {
  const alice = await appSignedIn(browser, 'alice@example.test');
  for (const where of ['admin/clients', 'admin/connector-tokens', 'admin/settings']) {
    await alice.goto(appUrl(where, loginUrl()));
    await expect(alice.getByTestId('app-forbidden')).toContainText('Only an admin of this server can see this.');
  }
  await alice.context().close();
});
