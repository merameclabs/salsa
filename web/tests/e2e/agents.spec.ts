import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, meOf } from './app-helpers.ts';
import { card, dialogToken, openInbox, pageApi } from './app-inbox-helpers.ts';
import { loginUrl } from './helpers.ts';

// A person's agents in the app: Your agents (`/app/me/agents`), in
// login mode (SALSA_LOGIN_URL), as erin, who holds prod-ssh (tagged prod: session.open and
// file.read are allowed there, shell.run is held). Each test mints its own connector token through
// Your agents' dialog and calls /mcp with it, declaring no elicitation. Tests run in parallel and
// share erin's list, so each finds its own row by its token's id, and never kills another test's
// agent.

const MCP_VERSION = '2026-07-28';

/** A tool's result at /mcp: its structuredContent and whether it is an error. */
interface ToolResult {
  sc: Record<string, unknown> & { code?: string; approval?: { id: string; url: string } };
  isError: boolean;
}

/** `tools/call` at /mcp with `Authorization: Bearer TOKEN`, declaring no elicitation. */
async function mcp(page: Page, token: string, tool: string, args: Record<string, unknown>): Promise<ToolResult> {
  const headers: Record<string, string> = {
    authorization: `Bearer ${token}`,
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    'mcp-protocol-version': MCP_VERSION,
    'mcp-method': 'tools/call',
    'mcp-name': tool,
  };
  if (typeof args['handle'] === 'string') headers['mcp-param-handle'] = args['handle'];
  const response = await page.request.post(`${loginUrl()}/mcp`, {
    headers,
    data: {
      jsonrpc: '2.0',
      id: 1,
      method: 'tools/call',
      params: {
        name: tool,
        arguments: args,
        _meta: {
          'io.modelcontextprotocol/protocolVersion': MCP_VERSION,
          'io.modelcontextprotocol/clientCapabilities': {},
          'salsa/structuredContent': true,
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-22', version: '22' },
        },
      },
    },
  });
  expect(response.status()).toBe(200);
  const body = (await response.json()) as {
    result: { resultType: string; structuredContent: ToolResult['sc']; isError: boolean };
  };
  expect(body.result.resultType).toBe('complete');
  return { sc: body.result.structuredContent, isError: body.result.isError };
}

/** Mints a token in Your agents' dialog, with shell_run and fs_read on prod-ssh, then opens a
 * session there with it: the token, its name, its agent's id, and the handle. */
async function setUp(page: Page): Promise<{ token: string; name: string; id: string; handle: string }> {
  const name = `agent-${randomBytes(4).toString('hex')}`;
  const made = await dialogToken(page, name, ['shell_run', 'fs_read'], ['prod-ssh']);
  const opened = await mcp(page, made.token, 'session_open', { target: 'prod-ssh', open_key: `${name}-a` });
  expect(opened.isError).toBe(false);
  // Its agent: the token's, for erin.
  const id = `${made.id}/for:${(await meOf(page)).id}`;
  return { token: made.token, name, id, handle: opened.sc['handle'] as string };
}

/** A test id's part for an agent id, as Your agents makes it. */
function part(id: string): string {
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

/** The agent's row's cells and buttons in Your agents. */
function itemOf(page: Page, id: string) {
  const p = part(id);
  return {
    load: page.getByTestId(`app-mine-load-${p}`),
    state: page.getByTestId(`app-mine-state-${p}`),
    kill: page.getByTestId(`app-mine-kill-${p}`),
    lift: page.getByTestId(`app-mine-lift-${p}`),
  };
}

test('an agent is killed and lifted from the page', async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const { token, name, id, handle } = await setUp(page);

  // Within 6 s, without a reload: one session, no job, active, with Kill.
  const item = itemOf(page, id);
  await expect(item.state).toBeVisible({ timeout: 6000 });
  await expect(page.getByTestId('app-mine-tokens')).toBeVisible();
  const row = page.locator('tr', { has: item.state });
  await expect(row.locator('th')).toHaveText(name);
  await expect(row).toContainText('prod-ssh');
  await expect(item.load).toHaveText('1 session · 0 running commands', { timeout: 6000 });
  await expect(item.state).toHaveText('Active');
  await expect(item.lift).toBeHidden();
  // The old page's section kept one height (128 px) above the person's terminal. Your agents is a
  // view of its own, beside no terminal: an agent's sessions coming and going never resize a
  // person's terminal in the workspace (watch.spec.ts's test of that).

  // Kill: the outcome, the item killed with Lift, and its calls refused.
  await item.kill.click();
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Killed ${name}: 1 session closed, 0 running commands stopped.`);
  await expect(item.state).toHaveText(/^Killed .*\d{1,2}:\d{2}/);
  await expect(item.lift).toBeVisible();
  await expect(item.kill).toBeHidden();
  await expect(item.load).toHaveText('0 sessions · 0 running commands');
  const refused = await mcp(page, token, 'fs_read', { handle, path: '/etc/passwd' });
  expect(refused.isError).toBe(true);
  expect(refused.sc.code).toBe('agent_killed');
  expect(refused.sc['retryable']).toBe(false);

  // Lift: active again, and the same read works in a new session.
  await item.lift.click();
  await expect(page.getByTestId('app-mine-status')).toHaveText(`Lifted the kill of ${name}: its calls are taken again.`);
  await expect(item.state).toHaveText('Active');
  await expect(item.kill).toBeVisible();
  const reopened = await mcp(page, token, 'session_open', { target: 'prod-ssh', open_key: `${name}-b` });
  expect(reopened.isError).toBe(false);
  const read = await mcp(page, token, 'fs_read', { handle: reopened.sc['handle'], path: '/etc/passwd' });
  expect(read.isError).toBe(false);
  expect(read.sc['content']).toContain('root:');
  await page.context().close();
});

test("a killed agent's confirmation is withdrawn", async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const { token, id, handle } = await setUp(page);
  const heldCall = await mcp(page, token, 'shell_run', { handle, cmd: 'echo withdrawn' });
  expect(heldCall.isError).toBe(true);
  expect(heldCall.sc.code).toBe('approval_required');
  const approval = heldCall.sc.approval!.id;
  await openInbox(page);
  const confirmItem = card(page, approval);
  await expect(confirmItem).toBeVisible({ timeout: 5000 });

  // Kill, from Your agents: the confirmation leaves the Inbox within 3 s, expired.
  await page.goBack();
  const item = itemOf(page, id);
  await expect(item.kill).toBeVisible({ timeout: 6000 });
  await item.kill.click();
  await expect(item.state).toHaveText(/^Killed /);
  await page.getByTestId('app-nav-inbox').click();
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  await expect(confirmItem).toHaveCount(0, { timeout: 3000 });
  const got = await pageApi(page, 'GET', `/me/approvals/${approval}`);
  expect(got.status).toBe(200);
  expect(got.body.status).toBe('expired');
  await page.context().close();
});
