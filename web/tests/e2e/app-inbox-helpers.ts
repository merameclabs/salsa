// The inbox's tests' shared steps: an act of the --dev agent held on
// a desktop tagged prod (the built-in policy holds a desktop act there) through MCP with no
// elicitation, so the call answers approval_required with its approval; and, on the login server,
// a person's connector token and MCP calls with it.
//
// On the --dev server every test's confirmations are the dev user's, and the suite runs on several
// workers: a test finds its own card by its approval's id (`card`), and never decides another's.

import { randomBytes } from 'node:crypto';

import { type Locator, type Page, type Route, expect } from '@playwright/test';

import { addTarget } from './app-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { changeWaiting, loginUrl } from './helpers.ts';

/** A held call's approval, as MCP's approval_required gives it. */
export interface Held {
  readonly id: string;
  readonly url: string;
}

/** A desktop act held for the --dev user's confirmation: its session, its call (to make again),
 * and its approval. */
export interface HeldAct extends Held {
  readonly handle: string;
  readonly act: Record<string, unknown>;
}

/** `result`'s approval, after checking that it is approval_required. */
export function heldOf(result: { sc: Record<string, unknown>; isError: boolean }): Held {
  expect(result.isError, JSON.stringify(result.sc)).toBe(true);
  expect(result.sc['code']).toBe('approval_required');
  const approval = result.sc['approval'] as Held;
  expect(approval.id).toMatch(/^ap-[0-9a-f]{24}$/);
  return approval;
}

/** Opens a session on the prod desktop `target` as the dev agent, and makes a click there that the
 * policy holds. */
export async function holdAct(page: Page, target: string, x = 200, y = 100): Promise<HeldAct> {
  const opened = await devMcp(page, 'session_open', { target, open_key: `inbox-${randomBytes(4).toString('hex')}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  const act = { handle, return: 'none', actions: [{ type: 'click', x, y }] };
  return { ...heldOf(await devMcp(page, 'act', act)), handle, act };
}

/** The card of confirmation `id`, in the inbox or on its page. */
export function card(page: Page, id: string): Locator {
  return page.locator(`[data-testid="app-confirm"][data-id="${id}"]`);
}

/** A test's own: the agent sessions and confirmations a page of the
 * dev user's may see, so that it can ask exact counts of what waits beside other tests'. */
export interface Mine {
  readonly sessions: Set<string>;
  readonly approvals: Set<string>;
}

/** Makes the app's reads of the agents' sessions and of the pending confirmations answer only
 * `mine`'s, of what the server answers. */
export async function onlyMine(page: Page, mine: Mine): Promise<void> {
  const keep = async (route: Route, kept: (item: Record<string, unknown>) => boolean) => {
    // A read the page gave up (it went elsewhere) fails as the page's own would.
    const response = await route.fetch().catch(() => null);
    if (response === null) return route.abort().catch(() => {});
    if (response.status() !== 200) return route.fulfill({ response });
    const body = (await response.json()) as { items: Record<string, unknown>[] };
    return route.fulfill({ response, json: { ...body, items: body.items.filter(kept) } }).catch(() => {});
  };
  await page.route(
    (u) => u.pathname === '/api/v1/me/agent-sessions',
    (route) => keep(route, (s) => mine.sessions.has(s['handle'] as string)),
  );
  await page.route(
    (u) => u.pathname === '/api/v1/me/approvals',
    (route) => keep(route, (a) => mine.approvals.has(a['id'] as string)),
  );
  // The app's one poller reads both, with the runs (`waiting_get`).
  await changeWaiting(page, 'sessions', (items) => items.filter((s) => mine.sessions.has(s['handle'] as string)));
  await changeWaiting(page, 'approvals', (items) => items.filter((a) => mine.approvals.has(a['id'] as string)));
}

/** The inbox, from the banner. */
export async function openInbox(page: Page): Promise<void> {
  await page.getByTestId('app-nav-inbox').click();
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  await expect(page.getByTestId('app-inbox-sessions-table').or(page.getByTestId('app-inbox-sessions-empty'))).toBeVisible();
}

const MCP_VERSION = '2026-07-28';

/** `tools/call` at the login server's /mcp (or `server`'s) with a connector token, declaring no
 * elicitation. */
export async function tokenMcp(page: Page, token: string, tool: string, args: Record<string, unknown>, server = loginUrl()): Promise<{ sc: Record<string, unknown>; isError: boolean }> {
  const headers: Record<string, string> = {
    authorization: `Bearer ${token}`,
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    'mcp-protocol-version': MCP_VERSION,
    'mcp-method': 'tools/call',
    'mcp-name': tool,
  };
  if (typeof args['handle'] === 'string') headers['mcp-param-handle'] = args['handle'];
  const response = await page.request.post(`${server}/mcp`, {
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
          'io.modelcontextprotocol/clientInfo': { name: 'salsa-e2e-inbox', version: '1' },
        },
      },
    },
  });
  expect(response.status(), await response.text()).toBe(200);
  const result = ((await response.json()) as { result: { structuredContent: Record<string, unknown>; isError: boolean } }).result;
  return { sc: result.structuredContent, isError: result.isError };
}

/** A call to the app's API from the signed-in page itself (its cookie, same-origin). */
export async function pageApi(page: Page, method: string, apiPath: string, body?: unknown): Promise<{ status: number; body: any }> {
  return page.evaluate(
    async ([m, p, b]) => {
      const response = await fetch(`/api/v1${p}`, {
        method: m,
        headers: b === undefined ? {} : { 'content-type': 'application/json' },
        ...(b === undefined ? {} : { body: JSON.stringify(b) }),
      });
      const text = await response.text();
      return { status: response.status, body: text === '' ? null : JSON.parse(text) };
    },
    [method, apiPath, body] as const,
  );
}

/** A connector token of the signed-in person's for `targets`, with shell_run: the token and its
 * agent. */
export async function mintToken(page: Page, targets: string[]): Promise<{ token: string; agent: string }> {
  const made = await pageApi(page, 'POST', '/me/connector-tokens', {
    name: `inbox-${randomBytes(4).toString('hex')}`,
    tools: ['shell_run'],
    targets,
    ttl_s: 3600,
  });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return { token: made.body.token as string, agent: made.body.agent as string };
}

/** A command on `target` held for the person's confirmation, with their token (on the login
 * server, or `server`): its session, its call (to make again), and its approval. */
export async function holdCommand(page: Page, token: string, target: string, cmd: string, server = loginUrl()): Promise<Held & { call: Record<string, unknown> }> {
  const opened = await tokenMcp(page, token, 'session_open', { target, open_key: `inbox-${randomBytes(4).toString('hex')}` }, server);
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const call = { handle: opened.sc['handle'] as string, cmd };
  return { ...heldOf(await tokenMcp(page, token, 'shell_run', call, server)), call };
}

/** Makes a connector token in Your agents' dialog (the person's page must be at `me/agents`), named
 * `name`, with `tools` on `targets`: the token, shown once, and its row's id. */
export async function dialogToken(page: Page, name: string, tools: string[], targets: string[]): Promise<{ token: string; id: string }> {
  await page.getByTestId('app-mine-token-new').click();
  const dialog = page.getByTestId('app-mine-new-dialog');
  await expect(dialog).toBeVisible();
  await page.getByTestId('app-mine-new-name').fill(name);
  for (const tool of tools) await dialog.locator(`[data-testid="app-mine-new-tool"][data-value="${tool}"]`).check();
  for (const target of targets) await addTarget(dialog, 'app-mine-new-targets', target);
  await page.getByTestId('app-mine-new-create').click();
  const secret = page.getByTestId('app-mine-made-token');
  await expect(secret).toHaveValue(/^salsa_ct_[A-Za-z0-9_-]{43}$/);
  const token = await secret.inputValue();
  await page.getByTestId('app-mine-made-done').click();
  await expect(dialog).toBeHidden();
  const row = page.locator('[data-testid^="app-mine-token-ct-"]').filter({ hasText: name });
  await expect(row).toHaveCount(1);
  return { token, id: (await row.getAttribute('data-testid'))!.replace('app-mine-token-', '') };
}
