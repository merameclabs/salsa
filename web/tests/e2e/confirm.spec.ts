import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl } from './app-helpers.ts';
import { card, dialogToken, openInbox } from './app-inbox-helpers.ts';
import { loginUrl } from './helpers.ts';

// Confirmations in the app, in login mode (SALSA_LOGIN_URL), as erin,
// who holds prod-ssh (tagged prod, so the built-in policy holds its commands) there: alice, bob,
// carol and dave's targets are pinned by other specs. Each test mints its own connector token
// through Your agents' dialog, and calls /mcp declaring no elicitation (`clientCapabilities: {}`),
// so a hold is approval_required. A held call shows in the app's Inbox and on its own page, the
// confirmation's link (`/app/confirmations/ID`). Tests run in parallel and share erin's list, so
// each finds its own card by its id.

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
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-21', version: '21' },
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

/** Mints a token in Your agents' dialog, shell_run on prod-ssh, then opens a session there with it:
 * the token, the handle, and a random suffix for the test's commands. */
async function setUp(page: Page): Promise<{ token: string; handle: string; suffix: string }> {
  const suffix = randomBytes(4).toString('hex');
  const { token } = await dialogToken(page, `e2e-${suffix}`, ['shell_run'], ['prod-ssh']);
  const opened = await mcp(page, token, 'session_open', { target: 'prod-ssh', open_key: `e2e-${suffix}` });
  expect(opened.isError).toBe(false);
  return { token, handle: opened.sc['handle'] as string, suffix };
}

/** A held call's approval: approval_required, with its id and URL. */
function held(result: ToolResult): { id: string; url: string } {
  expect(result.isError).toBe(true);
  expect(result.sc.code).toBe('approval_required');
  const approval = result.sc.approval;
  expect(approval?.id).toMatch(/^ap-[0-9a-f]{24}$/);
  return approval as { id: string; url: string };
}

test('a held action is confirmed from the page', async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const { token, handle, suffix } = await setUp(page);
  const call = { handle, cmd: `echo e2e-${suffix}` };
  const { id } = held(await mcp(page, token, 'shell_run', call));

  // Within 5 s, without a reload, the Inbox lists it, and the banner's Inbox counts it.
  await openInbox(page);
  const item = card(page, id);
  await expect(item).toBeVisible({ timeout: 5000 });
  await expect(page.getByTestId('app-inbox-confirms')).toBeVisible();
  await expect(item.getByTestId('app-confirm-plain')).toHaveText(`e2e-${suffix} wants to run a command on prod-ssh`);
  await expect(item.getByTestId('app-confirm-what')).toHaveText('Connector token · shell.run');
  await expect(item.getByTestId('app-confirm-detail')).toHaveText(`echo e2e-${suffix}`);
  await expect(item.getByTestId('app-confirm-why')).toBeHidden();
  await expect(item.getByTestId('app-confirm-expires')).toHaveText(/^Expires in \d+ (s|min)$/);
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText(/^[1-9][0-9]*\+?$/);
  // The old page's section stayed bounded (192 px) above the person's session; the app's Inbox is
  // a view of its own, and a confirmation coming leaves an open terminal's size unchanged
  // (app-inbox.spec.ts's test of that).

  // Confirm: the item goes, and the same call runs.
  await item.getByTestId('app-confirm-yes').click();
  await expect(item).toHaveCount(0);
  await expect(page.getByTestId('app-inbox-status')).toHaveText('Confirmed: run a command on prod-ssh.');
  const ran = await mcp(page, token, 'shell_run', call);
  expect(ran.isError).toBe(false);
  expect(ran.sc['head']).toContain(`e2e-${suffix}`);
  await page.context().close();
});

test('the confirm view declines an action', async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const { token, handle, suffix } = await setUp(page);
  const call = { handle, cmd: `echo decline-${suffix}` };
  const { id, url } = held(await mcp(page, token, 'shell_run', call));
  // The link opens the confirmation in the app.
  expect(url).toBe(appUrl(`confirmations/${id}`, loginUrl()));

  // The view shows the action alone, pending, with Confirm and Decline.
  await page.goto(url);
  const view = card(page, id);
  await expect(view).toBeVisible();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  await expect(view.getByTestId('app-confirm-plain')).toHaveText(`e2e-${suffix} wants to run a command on prod-ssh`);
  await expect(view.getByTestId('app-confirm-what')).toHaveText('Connector token · shell.run');
  await expect(view.getByTestId('app-confirm-detail')).toHaveText(`echo decline-${suffix}`);
  await expect(view.getByTestId('app-confirm-yes')).toBeVisible();
  await expect(page.getByTestId('app-confirm')).toHaveCount(1);
  await expect(page.getByTestId('app-home')).toHaveCount(0);

  // Decline: the view says so, the buttons go, and the same call is policy_denied.
  await view.getByTestId('app-confirm-no').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.');
  await expect(view.getByTestId('app-confirm-yes')).toBeHidden();
  await expect(view.getByTestId('app-confirm-no')).toBeHidden();
  const denied = await mcp(page, token, 'shell_run', call);
  expect(denied.isError).toBe(true);
  expect(denied.sc.code).toBe('policy_denied');
  expect(denied.sc['message']).toBe('erin@example.test declined this action');
  await page.context().close();
});

test('a long command is its first lines in the Inbox, which say that they are cut, and whole a press away and on its own page', async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const { token, handle, suffix } = await setUp(page);
  const lines = [`cat > note-${suffix} <<END`, ...Array.from({ length: 18 }, (_, k) => `line ${k + 1} of the note`), 'END; rm -rf old'];
  const long = lines.join('\n');
  const { id, url } = held(await mcp(page, token, 'shell_run', { handle, cmd: long }));

  await openInbox(page);
  const item = card(page, id);
  await expect(item).toBeVisible({ timeout: 5000 });
  const more = item.getByTestId('app-confirm-more');
  const summary = more.locator('summary');
  await expect(summary).toContainText('line 11 of the note');
  await expect(summary).not.toContainText('line 12 of the note');
  await expect(summary).toContainText('Cut here. Show all 20 lines');
  const all = item.getByTestId('app-confirm-detail');
  await expect(all).toBeHidden();
  // A press (the keyboard's too: it is a summary) shows all of it, above Confirm, in place of the few.
  await summary.focus();
  await page.keyboard.press('Enter');
  await expect(all).toHaveText(long, { useInnerText: true });
  await expect(item.locator('.confirm-few')).toBeHidden();
  await expect(summary).toHaveText('Show fewer lines', { useInnerText: true });
  expect(await all.evaluate((e, c) => (e.compareDocumentPosition(c as Node) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0, await item.getByTestId('app-confirm-yes').elementHandle())).toBe(true);

  // Its own page has it whole at once.
  await page.goto(url);
  const view = card(page, id);
  await expect(view.getByTestId('app-confirm-detail')).toHaveText(long, { useInnerText: true });
  await expect(view.getByTestId('app-confirm-more')).toHaveCount(0);
  await view.getByTestId('app-confirm-no').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.');
  await page.context().close();
});

test("an agent's text is shown as text", async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const alerts: string[] = [];
  page.on('dialog', (d) => {
    alerts.push(d.message());
    void d.dismiss();
  });
  const { token, handle } = await setUp(page);
  const cmd = "echo '<img src=x onerror=alert(1)>'";
  const why = '<b>trust me</b>';
  const { id, url } = held(await mcp(page, token, 'shell_run', { handle, cmd, justification: why }));

  await openInbox(page);
  const item = card(page, id);
  await expect(item).toBeVisible({ timeout: 5000 });
  await expect(item.getByTestId('app-confirm-detail')).toHaveText(cmd);
  await expect(item.getByTestId('app-confirm-why')).toHaveText(`In the agent’s words (Salsa hasn’t checked them):${why}`);
  await expect(item.getByTestId('app-confirm-why-text')).toHaveText(why);
  // No element came from the agent's text, in the inbox or on the confirmation's page.
  await expect(page.locator('img')).toHaveCount(0);
  await expect(page.locator('b')).toHaveCount(0);
  await page.goto(url);
  const view = card(page, id);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  await expect(view.getByTestId('app-confirm-detail')).toHaveText(cmd);
  await expect(view.getByTestId('app-confirm-why-text')).toHaveText(why);
  await expect(page.locator('img')).toHaveCount(0);
  await expect(page.locator('b')).toHaveCount(0);
  expect(alerts).toEqual([]);
  // Declined, so it leaves erin's list for the other tests.
  await view.getByTestId('app-confirm-no').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.');
  await page.context().close();
});
