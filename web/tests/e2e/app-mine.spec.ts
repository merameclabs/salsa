// Your agents in the app, on the login server: the app's counterpart of the
// old page's connected apps and connector tokens (oauth.spec.ts, connectors.spec.ts) and its Agents
// section (agents.spec.ts). As dave (ops and lab): a connector token made in the app is shown once
// and works at /mcp, then is refused at its next call once revoked; a token's agent with a session
// open is killed from the app (its session closed, its next call agent_killed) and lifted; an app
// connected through consent is listed, an admin's kill of it (frank's) shows who and can't be lifted
// by dave, and it is revoked. Each change is audited as dave.
//
// The suite runs three times over on two workers against one server, and dave's lists are shared:
// every name has a random suffix, and each test finds its own rows by their ids.

import { randomBytes } from 'node:crypto';

import { type Page, type Request, expect, test } from '@playwright/test';

import { addTarget, appSignedIn, appUrl, auditEntries, expectTargetOptions, expectTitle, headingFocused, meOf } from './app-helpers.ts';
import { type App, authorizeUrl, loginUrl, registerApp } from './helpers.ts';

const MCP_VERSION = '2026-07-28';

function env(name: string): string {
  const value = process.env[name];
  if (value === undefined || value === '') throw new Error(`${name} isn't set: run through playwright's global setup`);
  return value;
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
  const args = params['arguments'] as Record<string, unknown> | undefined;
  if (typeof args?.['handle'] === 'string') headers['mcp-param-handle'] = args['handle'];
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
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-mine', version: '1' },
        },
      },
    },
  });
  return { status: response.status(), body: response.status() === 200 ? await response.json() : null };
}

/** The MCP tools a token may call: its tools/list's names, or [] when refused. */
async function toolNames(page: Page, token: string): Promise<{ status: number; names: string[] }> {
  const { status, body } = await mcp(page, token, 'tools/list', {});
  return { status, names: status === 200 ? (body.result.tools as { name: string }[]).map((t) => t.name) : [] };
}

/** Makes a token in the dialog: shell_run and fs_read on dev-ssh. Its name, token and id. */
async function makeToken(page: Page): Promise<{ name: string; token: string; id: string }> {
  const name = `e2e-${randomBytes(4).toString('hex')}`;
  await page.getByTestId('app-mine-token-new').click();
  const dialog = page.getByTestId('app-mine-new-dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId('app-mine-new-targets-field')).toBeVisible();
  await page.getByTestId('app-mine-new-name').fill(name);
  await dialog.locator('[data-testid="app-mine-new-tool"][data-value="shell_run"]').check();
  await dialog.locator('[data-testid="app-mine-new-tool"][data-value="fs_read"]').check();
  await addTarget(dialog, 'app-mine-new-targets', 'dev-ssh');
  await page.getByTestId('app-mine-new-create').click();
  const secret = page.getByTestId('app-mine-made-token');
  await expect(secret).toHaveValue(/^salsa_ct_[A-Za-z0-9_-]{43}$/);
  const token = await secret.inputValue();
  await page.getByTestId('app-mine-made-done').click();
  await expect(dialog).toBeHidden();
  const row = page.locator('[data-testid^="app-mine-token-ct-"]').filter({ hasText: name });
  await expect(row).toHaveCount(1);
  const id = (await row.getAttribute('data-testid'))!.replace('app-mine-token-', '');
  return { name, token, id };
}

/** A test id's part for an agent id, as the view makes it. */
function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

/** The audit's entries by `actor` about `subject`, as their actions. */
function actions(actor: string, subject: string): string[] {
  return auditEntries(env('SALSA_E2E_LOGIN_STATE'))
    .filter((e) => e.actor === actor && e.subject === subject)
    .map((e) => e.action);
}

test('a connector token made in the app is shown once, works at /mcp, and is refused once revoked @app', async ({ browser }) => {
  const page = await appSignedIn(browser, 'dave@example.test');
  const dave = (await meOf(page)).id;
  // Your agents, from the user's menu.
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-mine').click();
  await expect(page).toHaveURL(/\/app\/me\/agents$/);
  await expectTitle(page, 'Your agents · Salsa');
  await headingFocused(page);
  await expect(page.getByTestId('app-mine-apps')).toBeVisible();
  // How to connect an app is under Connect an app, which shows it when pressed while folded.
  const how = page.getByTestId('app-mine-connect');
  if (!(await how.isVisible())) await page.getByTestId('app-mine-connect-show').click();
  await expect(how).toBeVisible();
  await expect(how).toHaveText(`claude mcp add --transport http salsa ${loginUrl()}/mcp`);
  await expect(page.getByTestId('app-mine-tokens')).toBeVisible();

  // The dialog: a modal, five tools, dave's targets; Make with nothing chosen names what it lacks.
  await page.getByTestId('app-mine-token-new').click();
  const dialog = page.getByTestId('app-mine-new-dialog');
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId('app-mine-new-name')).toBeFocused();
  expect(await dialog.evaluate((d) => (d as HTMLDialogElement).matches(':modal'))).toBe(true);
  const tools = dialog.getByTestId('app-mine-new-tool');
  await expect(tools).toHaveCount(5);
  expect(await tools.evaluateAll((boxes) => boxes.map((b) => (b as HTMLInputElement).value))).toEqual([
    'shell_run',
    'shell_write',
    'fs_read',
    'fs_write',
    'wait_event',
  ]);
  await expectTargetOptions(dialog, 'app-mine-new-targets-field', ['dev-ssh', 'lab-ssh']);
  // Tab with Targets' list open goes on to the lifetime: the list, a scroller at thousands, is no
  // stop of Tab (app-targets-thousands.spec.ts presses Tab with one that scrolls).
  const targetsField = dialog.getByTestId('app-mine-new-targets-field');
  await targetsField.press('ArrowDown');
  await expect(dialog.getByTestId('app-mine-new-targets-field-list')).toBeVisible();
  await expect(dialog.getByTestId('app-mine-new-targets-field-list')).toHaveJSProperty('tabIndex', -1);
  await targetsField.press('Tab');
  await expect(page.getByTestId('app-mine-new-ttl')).toBeFocused();
  // A name that matches nothing: said, and Enter adds nothing and doesn't send the form.
  await targetsField.fill('nope-nope');
  await expect(dialog.getByTestId('app-mine-new-targets-field-status')).toHaveText('No other target of yours matches “nope-nope”.');
  await targetsField.press('Enter');
  await expect(targetsField).toBeFocused();
  await expect(dialog.getByTestId('app-mine-new-targets-chosen-target')).toHaveCount(0);
  await expect(dialog).not.toContainText('Give it a name');
  // With the list open again, Make (under it) is pressed: the list closes, and the press is Make's.
  await targetsField.fill('');
  await expect(dialog.getByTestId('app-mine-new-targets-field-list')).toBeVisible();
  await expect(page.getByTestId('app-mine-new-ttl')).toHaveValue('3600');
  await page.getByTestId('app-mine-new-create').click();
  await expect(dialog).toContainText('Give it a name');
  await expect(dialog).toContainText('Choose one tool or more.');
  await expect(dialog).toContainText('Choose one target or more.');
  // A name in full, left with Tab: added, and what was said of Targets goes (the
  // field kept it as if chosen, and the token was made without it).
  const added = (target: string) => dialog.locator(`[data-testid="app-mine-new-targets-chosen-target"][data-value="${target}"]`);
  await targetsField.fill('lab-ssh');
  await expect(dialog.getByTestId('app-mine-new-targets-field-option')).toHaveCount(1);
  await targetsField.press('Tab');
  await expect(added('lab-ssh')).toBeVisible();
  await expect(targetsField).toHaveValue('');
  await expect(dialog).not.toContainText('Choose one target or more.');
  // A name that is none, left there: Make refuses it at Targets.
  await targetsField.fill('nope-nope');
  await page.getByTestId('app-mine-new-create').click();
  await expect(dialog.locator('#app-mine-new-targets-error')).toHaveText('“nope-nope” isn’t added: choose it from the list, or clear the field.');
  await expect(targetsField).toHaveAttribute('aria-invalid', 'true');
  // A listed name, then Make clicked under its open list: added as the field is left, and the
  // press is still Make's (the name's error goes, a tool's stays), with nothing said of Targets.
  await page.getByTestId('app-mine-new-name').fill('e2e-held');
  await targetsField.fill('dev-ssh');
  await expect(dialog.getByTestId('app-mine-new-targets-field-option')).toHaveCount(1);
  await page.getByTestId('app-mine-new-create').click();
  await expect(added('dev-ssh')).toBeVisible();
  await expect(dialog).not.toContainText('Give it a name');
  await expect(dialog).toContainText('Choose one tool or more.');
  await expect(dialog.locator('#app-mine-new-targets-error')).toBeHidden();
  await page.getByTestId('app-mine-new-cancel').click();
  await expect(dialog).toBeHidden();

  // Made: the token once, read-only and selected, with how to use it.
  const { name, token, id } = await makeToken(page);
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Made the token ${name}.`);
  expect(await page.content()).not.toContain(token);
  expect(page.url()).not.toContain(token);
  const stored = await page.evaluate(() => JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage }));
  expect(stored).not.toContain(token);
  const agent = `${id}/for:${dave}`;
  await expect(page.getByTestId(`app-mine-state-${part(agent)}`)).toHaveText('Active');

  // It works at /mcp, scoped to its tools.
  expect(await toolNames(page, token)).toEqual({ status: 200, names: ['session_open', 'session_close', 'shell_run', 'fs_read'] });

  // Revoke: a dialog with Cancel focused; then the row goes, and the token's next call is refused.
  await page.getByTestId(`app-mine-revoke-${id}`).click();
  await expect(page.getByTestId('app-mine-revoke-dialog')).toContainText(`Revoke the token ${name}?`);
  await expect(page.getByTestId('app-mine-revoke-cancel')).toBeFocused();
  await page.getByTestId('app-mine-revoke-confirm').click();
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Revoked the token ${name}.`);
  await expect(page.getByTestId(`app-mine-token-${id}`)).toHaveCount(0);
  expect((await toolNames(page, token)).status).toBe(401);

  // Audited as dave.
  expect(actions(dave, id)).toEqual(['connector_token.created', 'connector_token.revoked']);
  await page.context().close();
});

test("a token's agent is killed from the app, its session closed and its calls refused, and lifted @app", async ({ browser }) => {
  const page = await appSignedIn(browser, 'dave@example.test', 'me/agents');
  const dave = (await meOf(page)).id;
  const { name, token, id } = await makeToken(page);
  const agent = `${id}/for:${dave}`;
  const opened = await mcp(page, token, 'tools/call', { name: 'session_open', arguments: { target: 'dev-ssh', open_key: `${name}-a` } });
  expect(opened.body.result.isError).toBe(false);
  const handle = opened.body.result.structuredContent.handle as string;

  // Its load follows its session within the page's poll.
  const load = page.getByTestId(`app-mine-load-${part(agent)}`);
  await expect(load).toHaveText('1 session · 0 running commands', { timeout: 10_000 });

  // Kill: the answer comes once it is enforced. Lift takes Kill's place, with the focus.
  await page.getByTestId(`app-mine-kill-${part(agent)}`).click();
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Killed ${name}: 1 session closed, 0 running commands stopped.`);
  await expect(page.getByTestId(`app-mine-state-${part(agent)}`)).toHaveText(/^Killed /);
  await expect(page.getByTestId(`app-mine-lift-${part(agent)}`)).toBeFocused();
  await expect(load).toHaveText('0 sessions · 0 running commands');
  const refused = await mcp(page, token, 'tools/call', { name: 'fs_read', arguments: { handle, path: '/etc/hostname' } });
  expect(refused.body.result.isError).toBe(true);
  expect(refused.body.result.structuredContent.code).toBe('agent_killed');

  // Lift, by the keyboard: active again, Kill focused, and a new session's read works.
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Lifted the kill of ${name}: its calls are taken again.`);
  await expect(page.getByTestId(`app-mine-state-${part(agent)}`)).toHaveText('Active');
  await expect(page.getByTestId(`app-mine-kill-${part(agent)}`)).toBeFocused();
  const again = await mcp(page, token, 'tools/call', { name: 'session_open', arguments: { target: 'dev-ssh', open_key: `${name}-b` } });
  expect(again.body.result.isError).toBe(false);
  const read = await mcp(page, token, 'tools/call', {
    name: 'fs_read',
    arguments: { handle: again.body.result.structuredContent.handle, path: '/etc/passwd' },
  });
  expect(read.body.result.isError).toBe(false);
  expect(actions(dave, agent)).toEqual(['agent.killed', 'agent.lifted']);

  // Done with it.
  await page.getByTestId(`app-mine-revoke-${id}`).click();
  await page.getByTestId('app-mine-revoke-confirm').click();
  await expect(page.getByTestId(`app-mine-token-${id}`)).toHaveCount(0);
  await page.context().close();
});

/** The browser's request to the app's callback, once `act` runs. */
async function callback(page: Page, app: App, act: () => Promise<void>): Promise<URL> {
  const prefix = `http://127.0.0.1:${app.port}/callback?`;
  const request = page.waitForRequest((r: Request) => r.url().startsWith(prefix));
  await act();
  return new URL((await request).url());
}

test("an app connected through consent is listed, an admin's kill of it isn't the person's to lift, and it is revoked @app", async ({ browser }) => {
  const app = await registerApp('e2e-mine', 'Mine App');
  const page = await appSignedIn(browser, 'dave@example.test', 'me/agents');
  const dave = (await meOf(page)).id;
  // The consent, on the app's consent page in another tab.
  const consent = await page.context().newPage();
  await consent.goto(authorizeUrl(app, 'mine'));
  await expect(consent.getByTestId('app-consent-request')).toBeVisible();
  await callback(consent, app, () => consent.getByTestId('app-consent-allow').click());
  await consent.close();

  // It shows within the page's poll, with no reload.
  const row = page.locator('[data-testid^="app-mine-app-g-"]').filter({ hasText: app.name });
  await expect(row).toHaveCount(1, { timeout: 10_000 });
  const grant = (await row.getAttribute('data-testid'))!.replace('app-mine-app-', '');
  const listed = await page.evaluate(async () => (await (await fetch('/api/v1/me/apps?limit=200')).json()) as { items: { id: string; agent: string }[] });
  const agent = listed.items.find((a) => a.id === grant)!.agent;
  await expect(page.getByTestId('app-mine-apps-table')).toContainText(app.clientId);
  await expect(page.getByTestId(`app-mine-state-${part(agent)}`)).toHaveText('Active');

  // frank (an admin) kills it: dave sees who, and has no Lift; the API refuses his lift.
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/agents');
  const killed = await frank.evaluate(async (id) => {
    const r = await fetch(`/api/v1/admin/agents/${encodeURIComponent(id)}/kill`, { method: 'POST' });
    return r.status;
  }, agent);
  expect(killed).toBe(200);
  await page.reload();
  await expect(page.getByTestId(`app-mine-state-${part(agent)}`)).toHaveText(/^Killed .* by frank@example\.test: only an admin can lift it$/);
  await expect(page.getByTestId(`app-mine-lift-${part(agent)}`)).toHaveCount(0);
  await expect(page.getByTestId(`app-mine-kill-${part(agent)}`)).toHaveCount(0);
  const lift = await page.evaluate(async (id) => (await fetch(`/api/v1/me/agents/${encodeURIComponent(id)}/lift`, { method: 'POST' })).status, agent);
  expect(lift).toBe(403);
  const lifted = await frank.evaluate(async (id) => (await fetch(`/api/v1/admin/agents/${encodeURIComponent(id)}/lift`, { method: 'POST' })).status, agent);
  expect(lifted).toBe(204);
  await frank.context().close();

  // Revoke: the row goes, and the focus goes to the apps' heading.
  await page.reload();
  await page.getByTestId(`app-mine-revoke-${grant}`).click();
  await expect(page.getByTestId('app-mine-revoke-dialog')).toContainText(`Revoke ${app.name}?`);
  await page.getByTestId('app-mine-revoke-confirm').click();
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Revoked ${app.name}.`);
  await expect(row).toHaveCount(0);
  await expect(page.locator('#app-mine-apps-heading')).toBeFocused();
  expect(actions(dave, grant)).toContain('consent.revoked');
  await page.context().close();
  app.server.close();
});

test("--dev's browser, no person, has no Your agents in its menu, and the view says why @app", async ({ page }) => {
  await page.goto(appUrl('me/agents'));
  await expectTitle(page, 'Your agents · Salsa');
  await expect(page.getByTestId('app-mine-dev')).toContainText('In dev mode no one signs in');
  await page.getByTestId('app-user-menu').click();
  await expect(page.getByTestId('app-menu-preferences')).toBeVisible();
  await expect(page.getByTestId('app-menu-mine')).toHaveCount(0);
});
