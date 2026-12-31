import { randomBytes } from 'node:crypto';

import { type Page, type Request, expect, test } from '@playwright/test';

import { addTarget, appSignedIn, appUrl, expectTargetOptions, noSidewaysScroll } from './app-helpers.ts';
import { authorizeUrl, loginUrl, registerApp } from './helpers.ts';

// Connector tokens and consent narrowing, in login mode (SALSA_LOGIN_URL), as dave, who
// holds dev-ssh and lab-ssh there: alice, bob and carol's targets are pinned by other specs. The
// suite runs three times over on two workers against one server, so every token and client name
// has a random suffix. In the app: connector tokens and connected
// apps are in Your agents (`/app/me/agents`), and consent is the app's consent page.

const MCP_VERSION = '2026-07-28';

/** `tools/list` at /mcp with `Authorization: Bearer TOKEN`, as the checks' oauth.py sends it. */
async function toolsList(page: Page, token: string): Promise<{ status: number; names: string[] }> {
  const response = await page.request.post(`${loginUrl()}/mcp`, {
    headers: {
      authorization: `Bearer ${token}`,
      'content-type': 'application/json',
      accept: 'application/json, text/event-stream',
      'mcp-protocol-version': MCP_VERSION,
      'mcp-method': 'tools/list',
    },
    data: {
      jsonrpc: '2.0',
      id: 1,
      method: 'tools/list',
      params: {
        _meta: {
          'io.modelcontextprotocol/protocolVersion': MCP_VERSION,
          'io.modelcontextprotocol/clientCapabilities': {},
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-20', version: '20' },
        },
      },
    },
  });
  if (response.status() !== 200) return { status: response.status(), names: [] };
  const body = (await response.json()) as { result: { tools: { name: string }[] } };
  return { status: 200, names: body.result.tools.map((t) => t.name) };
}

/** A box of the new token's dialog: a tool. */
function choice(page: Page, kind: 'tool', value: string) {
  return page.getByTestId('app-mine-new-dialog').locator(`[data-testid="app-mine-new-${kind}"][data-value="${value}"]`);
}

/** Your agents' row of a token, by its name. */
function tokenRow(page: Page, name: string) {
  return page.getByTestId('app-mine-tokens-table').locator('tr').filter({ has: page.locator('[data-testid^="app-mine-token-ct-"]', { hasText: name }) });
}

/** Mints a token in the dialog: shell_run and fs_read on dev-ssh, an hour. Its name and token. */
async function mint(page: Page): Promise<{ name: string; token: string }> {
  const name = `e2e-${randomBytes(4).toString('hex')}`;
  await page.getByTestId('app-mine-token-new').click();
  const dialog = page.getByTestId('app-mine-new-dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByTestId('app-mine-new-targets-field')).toBeVisible();
  await page.getByTestId('app-mine-new-name').fill(name);
  await choice(page, 'tool', 'shell_run').check();
  await choice(page, 'tool', 'fs_read').check();
  await addTarget(dialog, 'app-mine-new-targets', 'dev-ssh');
  await page.getByTestId('app-mine-new-create').click();
  const secret = page.getByTestId('app-mine-made-token');
  await expect(secret).toHaveValue(/^salsa_ct_[A-Za-z0-9_-]{43}$/);
  return { name, token: await secret.inputValue() };
}

test('a connector token is shown once and works at /mcp', async ({ browser }) => {
  const page = await appSignedIn(browser, 'dave@example.test', 'me/agents');
  const section = page.getByTestId('app-mine-tokens');
  await expect(section).toBeVisible();
  await expect(section).toHaveAccessibleName('Connector tokens');

  // The dialog: five tools, dave's two targets, a modal, and nothing made until a name, a tool and
  // a target are chosen.
  await page.getByTestId('app-mine-token-new').click();
  const dialog = page.getByTestId('app-mine-new-dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveAccessibleName('New connector token');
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
  await expect(page.getByTestId('app-mine-new-ttl')).toHaveValue('3600');
  const create = page.getByTestId('app-mine-new-create');
  const secret = page.getByTestId('app-mine-made-token');
  /** Make, with something missing: the dialog says what, and makes nothing. */
  const refused = async (missing: RegExp) => {
    await create.click();
    await expect(dialog).toContainText(missing);
    await expect(secret).toHaveCount(0);
  };
  await refused(/Give it a name/);
  const name = `e2e-${randomBytes(4).toString('hex')}`;
  await page.getByTestId('app-mine-new-name').fill(name);
  await refused(/Choose one tool or more\./);
  await choice(page, 'tool', 'shell_run').check();
  await refused(/Choose one target or more\./);
  await choice(page, 'tool', 'fs_read').check();
  await addTarget(dialog, 'app-mine-new-targets', 'dev-ssh');
  await expect(create).toBeEnabled();

  // Made: the token, once, in a read-only input.
  await create.click();
  await expect(secret).toHaveValue(/^salsa_ct_[A-Za-z0-9_-]{43}$/);
  await expect(secret).toHaveAttribute('readonly', '');
  await expect(dialog).toContainText('Copy it now: Salsa won’t show it again.');
  const token = await secret.inputValue();

  // It works at /mcp, scoped to its tools.
  const listed = await toolsList(page, token);
  expect(listed).toEqual({ status: 200, names: ['session_open', 'session_close', 'shell_run', 'fs_read'] });

  // Done: the token leaves the page; the list shows it without it.
  await page.getByTestId('app-mine-made-done').click();
  await expect(dialog).toBeHidden();
  await expect(secret).toHaveCount(0);
  expect(await page.content()).not.toContain(token);
  const row = tokenRow(page, name);
  await expect(row).toHaveCount(1);
  await expect(row.locator('[data-testid^="app-mine-token-"]')).toHaveAttribute('data-testid', /^app-mine-token-ct-[0-9a-f]{24}$/);
  // Its name, tools, targets, when it expires, and what it has open now.
  const cells = await row.locator('th, td').allTextContents();
  expect(cells.slice(0, 3)).toEqual([name, 'shell_run, fs_read', 'dev-ssh']);
  expect(cells[3]).not.toBe('');
  expect(cells[4]).not.toBe('');
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Made the token ${name}.`);
  // Never in storage or the URL.
  expect(page.url()).not.toContain(token);
  const stored = await page.evaluate(() => JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage }));
  expect(stored).not.toContain(token);
  // The view stays in the window's width.
  await noSidewaysScroll(page);
  await page.context().close();
});

test('revoking a connector token ends it', async ({ browser }) => {
  const page = await appSignedIn(browser, 'dave@example.test', 'me/agents');
  const { name, token } = await mint(page);
  await page.getByTestId('app-mine-made-done').click();
  expect((await toolsList(page, token)).status).toBe(200);
  const row = tokenRow(page, name);
  await expect(row).toHaveCount(1);
  await row.locator('[data-testid^="app-mine-revoke-"]').click();
  await page.getByTestId('app-mine-revoke-confirm').click();
  await expect(row).toHaveCount(0);
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Revoked the token ${name}.`);
  expect((await toolsList(page, token)).status).toBe(401);
  await page.context().close();
});

/** The box of `target` on the app's consent page. */
function box(page: Page, target: string) {
  return page.locator(`[data-testid="app-consent-target"][data-value="${target}"]`);
}

test("consent can narrow an app's targets", async ({ browser }) => {
  const app = await registerApp('e2e-narrow', 'E2E Narrow');
  const page = await appSignedIn(browser, 'dave@example.test');
  await page.goto(authorizeUrl(app, 'narrow'));
  await expect(page.getByTestId('app-consent-request')).toBeVisible();
  // Both of dave's targets, checked; each box's label is exactly its name.
  await expect(page.getByTestId('app-consent-targets').locator('label')).toHaveText(['dev-ssh', 'lab-ssh']);
  await expect(box(page, 'dev-ssh')).toBeChecked();
  await expect(box(page, 'lab-ssh')).toBeChecked();
  const allow = page.getByTestId('app-consent-allow');
  await box(page, 'dev-ssh').uncheck();
  await box(page, 'lab-ssh').uncheck();
  // None checked: Allow says so, and sends nothing.
  let called = false;
  const prefix = `http://127.0.0.1:${app.port}/callback?`;
  page.on('request', (r) => {
    if (r.url().startsWith(prefix)) called = true;
  });
  await allow.click();
  await expect(page.getByTestId('app-consent-targets')).toHaveAttribute('aria-invalid', 'true');
  await expect(page.getByTestId('app-consent-targets')).toContainText('Tick at least one target');
  expect(called).toBe(false);
  await box(page, 'dev-ssh').check();
  await expect(allow).toBeEnabled();

  // Allow, narrowed to dev-ssh: the browser goes to the redirect with a code.
  const request = page.waitForRequest((r: Request) => r.url().startsWith(prefix));
  await allow.click();
  const url = new URL((await request).url());
  expect(url.searchParams.get('code')).toMatch(/^[A-Za-z0-9_-]{43}$/);
  await page.waitForURL((u) => u.href.startsWith(prefix));
  await expect(page.locator('p')).toHaveText('back in the app');

  // Connected apps shows the narrowing.
  await page.goto(appUrl('me/agents', loginUrl()));
  const row = page.getByTestId('app-mine-apps-table').locator('tr').filter({ has: page.locator('[data-testid^="app-mine-app-g-"]', { hasText: app.name }) });
  await expect(row).toHaveCount(1);
  const cells = await row.locator('th, td').allTextContents();
  // Its name with its ID under it, then its targets.
  await expect(row.locator('th [data-testid^="app-mine-app-g-"]')).toHaveText(app.name);
  await expect(row.locator('th code')).toHaveText(app.clientId);
  expect(cells[1]).toBe('dev-ssh');

  // The same authorization again starts with dev-ssh checked and lab-ssh unchecked.
  await page.goto(authorizeUrl(app, 'narrow'));
  await expect(page.getByTestId('app-consent-request')).toBeVisible();
  await expect(box(page, 'dev-ssh')).toBeChecked();
  await expect(box(page, 'lab-ssh')).not.toBeChecked();
  await page.context().close();
  app.server.close();
});
