// The Agents pages' tables hold the longest values the server takes, at
// 1280 × 800, 1024 × 768, 834 × 1112 and 768 × 1024, with no sideways scroll in the page or a table's region, and each
// row's actions inside its table. The kills table with its longest values (a
// 63-character name, a 200-character reason) and the rest: a principal with many roles (one of
// them 63 characters), an LLM provider with the longest name, model, base URL and roles, a hosted
// client with the longest client ID and name, allowed by a person whose agent of it is killed, and a
// connector token with the longest name and every tool, killed (a kill's state says by whom). Its
// pills stay whole.
//
// The login server's lists are shared with the tests beside this one: each value holds a random
// mark, and the test removes what it made.

import { randomBytes, generateKeyPairSync } from 'node:crypto';

import type { Server } from 'node:http';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, menuWhole, noSidewaysScroll } from './app-helpers.ts';
import { laidOut } from './app-overflow-helpers.ts';
import { type App, authorizeUrl, loginUrl } from './helpers.ts';

// 1024 with the navigation open, and 834 (a tablet's), are where a table's rows outgrow its room
// above the 44rem that folds it (the tokens' table scrolled 30 px at 1024).
const SIZES = [
  { width: 1280, height: 800 },
  { width: 1024, height: 768 },
  { width: 834, height: 1112 },
  { width: 768, height: 1024 },
] as const;

/** Sets the window to `size` and waits until the shell has the width's navigation, laid out. */
async function resize(page: Page, size: (typeof SIZES)[number]): Promise<void> {
  await page.setViewportSize(size);
  await expect(page.getByTestId('app-shell')).toHaveAttribute('data-layout', size.width >= 1024 ? 'wide' : 'narrow');
  await page.evaluate(laidOut);
}

/** `length` lowercase letters and digits from `mark`, with no space or dash to break at. */
function word(mark: string, length: number): string {
  return (mark + 'x'.repeat(length)).slice(0, length);
}

/** A request from the page, as the app makes it: its status and body. */
async function call(page: Page, method: string, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; text: string }> {
  return page.evaluate(
    async ({ method, path, body, headers }) => {
      const r = await fetch(`/api/v1${path}`, {
        method,
        headers: body === undefined ? headers : { 'content-type': 'application/json', ...headers },
        body: body === undefined ? null : JSON.stringify(body),
      });
      return { status: r.status, text: await r.text() };
    },
    { method, path, body, headers },
  );
}

/** Each table region on the page fits: it doesn't scroll sideways, its right edge is in the
 * window, and so is each of its rows' buttons; and the page doesn't scroll sideways. */
async function fits(page: Page, where: string): Promise<void> {
  await noSidewaysScroll(page);
  const regions = await page.locator('main [data-testid$="-region"]').evaluateAll((all, width) =>
    all.map((region) => {
      const box = region.getBoundingClientRect();
      const cut = Array.from(region.querySelectorAll('tbody button, tbody a'))
        .filter((b) => b.getBoundingClientRect().right > Math.min(box.right, width) + 0.5)
        .map((b) => b.getAttribute('data-testid') ?? b.textContent);
      return { id: region.getAttribute('data-testid'), scroll: region.scrollWidth, client: region.clientWidth, right: box.right, cut };
    }),
  page.viewportSize()?.width ?? 0);
  expect(regions.length, `${where}: its tables`).toBeGreaterThan(0);
  for (const r of regions) {
    expect(r.scroll, `${where}: ${r.id} scrolls sideways`).toBeLessThanOrEqual(r.client);
    expect(r.right, `${where}: ${r.id} runs past the window`).toBeLessThanOrEqual(page.viewportSize()?.width ?? 0);
    expect(r.cut, `${where}: ${r.id}'s buttons cut off`).toEqual([]);
  }
  // A pill is one line, its word whole.
  const pills = await page.locator('main tbody .ds-pill').evaluateAll((all) =>
    all.filter((p) => p.getBoundingClientRect().height > 2.5 * parseFloat(getComputedStyle(p).fontSize)).map((p) => p.textContent),
  );
  expect(pills, `${where}: pills on two lines`).toEqual([]);
}

/** Answers the page's reads of `path` (an admin list) with only the items `keep` keeps. */
async function onlyRows(page: Page, path: string, keep: (item: Record<string, unknown>) => boolean): Promise<void> {
  await page.route((url) => url.pathname === `/api/v1${path}`, async (route) => {
    // The server takes a browser's request from its own pages only (route.fetch drops the header).
    const response = await route.fetch({ headers: { ...route.request().headers(), 'sec-fetch-site': 'same-origin' } });
    expect(response.status(), `${route.request().url()}: ${await response.text()}`).toBe(200);
    const body = (await response.json()) as { items: Record<string, unknown>[] };
    await route.fulfill({ response, json: { ...body, items: body.items.filter(keep), next_cursor: null } });
  });
}

test("the Agents pages' tables fit the longest names, roles, models, URLs and reasons, at 1280 and at a tablet's width @app", async ({ browser }) => {
  test.setTimeout(120_000);
  const mark = randomBytes(4).toString('hex');
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/agents');
  const dave = await appSignedIn(browser, 'dave@example.test');
  const principal = `${mark}-`.padEnd(63, 'p');
  const provider = `${mark}-`.padEnd(63, 'v');
  const client = `${mark}-`.padEnd(63, 'c');
  let principalMade: { id: string; etag: string } | null = null;
  let tokenId: string | null = null;
  /** The agents this test killed besides its principal: their kills are lifted at its end. */
  const kills: string[] = [];
  try {
    // A principal with many roles, one of them 63 characters, killed for the longest reason.
    const { publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
    const { kty, crv, x, y } = publicKey.export({ format: 'jwk' });
    const roles = ['database-administrators', 'infrastructure-oncall', 'ops', 'lab', 'developers', 'security-auditors', 'release-managers', 'support', 'build', 'qa', 'data-science', 'networking', word(mark, 63)];
    const made = await call(frank, 'PUT', `/admin/principals/${principal}`, { jwk: { kty, crv, x, y }, roles }, { 'if-none-match': '*' });
    expect(made.status, made.text).toBe(201);
    const p = JSON.parse(made.text) as { id: string; etag: string };
    principalMade = p;
    const reason = `It was pushed to a public repository, so it stays killed until its owner replaces it. https://git.example/${word(mark, 60)} and more`.padEnd(200, '.');
    const killed = await call(frank, 'POST', `/admin/agents/${encodeURIComponent(p.id)}/kill`, { reason });
    expect(killed.status, killed.text).toBe(200);

    // An LLM provider with the longest of each: name, model, base URL, and four roles of 63.
    const put = await call(
      frank,
      'PUT',
      `/admin/providers/${provider}`,
      {
        kind: 'anthropic',
        model: word(mark, 128),
        base_url: `http://127.0.0.1:9/${word(mark, 200)}/${word(mark, 280)}`.slice(0, 512),
        roles: [1, 2, 3, 4].map((n) => `${n}${word(mark, 62)}`),
        run_tokens: 100_000_000,
        key: 'sk-e2e-wrap',
      },
      { 'if-none-match': '*' },
    );
    expect(put.status, put.text).toBe(201);

    // A hosted client with the longest client ID and name, which dave allows, and whose agent of dave
    // frank kills.
    const clientName = word(mark, 100);
    const registered = await call(frank, 'PUT', `/admin/clients/${client}`, { name: clientName, redirect_uris: ['http://127.0.0.1/callback'] }, { 'if-none-match': '*' });
    expect(registered.status, registered.text).toBe(201);
    const app: App = { clientId: client, name: clientName, port: 9, server: null as unknown as Server };
    // The callback is answered here, so that dave's page lands there before going back to the app,
    // whose origin dave's requests below come from.
    await dave.route('http://127.0.0.1:9/callback**', (r) => r.fulfill({ contentType: 'text/html', body: '<!doctype html><title>app</title><p>back in the app</p>' }));
    await dave.goto(authorizeUrl(app, 'wrap'));
    await dave.getByTestId('app-consent-allow').click();
    await dave.waitForURL(/^http:\/\/127\.0\.0\.1:9\/callback\?/);
    await dave.goto(appUrl('', loginUrl()));
    const clients = JSON.parse((await call(frank, 'GET', '/admin/clients?limit=200')).text) as { items: { client_id: string; grants: { agent: string }[] }[] };
    const grant = clients.items.find((c) => c.client_id === client)?.grants[0];
    expect(grant, "dave's agent of the client").toBeDefined();
    const grantKilled = await call(frank, 'POST', `/admin/agents/${encodeURIComponent(grant!.agent)}/kill`, {});
    expect(grantKilled.status, grantKilled.text).toBe(200);
    kills.push(grant!.agent);

    // dave's connector token with the longest name and every tool.
    const token = await call(dave, 'POST', '/me/connector-tokens', { name: word(mark, 64), tools: ['shell_run', 'shell_write', 'fs_read', 'fs_write', 'wait_event'], targets: ['dev-ssh'], ttl_s: 3600 });
    expect(token.status, token.text).toBe(201);
    const t = JSON.parse(token.text) as { id: string; agent: string };
    tokenId = t.id;
    // Killed by frank: its state says when and by whom (an email), and its row's button is Lift.
    const tokenKilled = await call(frank, 'POST', `/admin/agents/${encodeURIComponent(t.agent)}/kill`, {});
    expect(tokenKilled.status, tokenKilled.text).toBe(200);
    kills.push(t.agent);

    // Each page's state shows as a pill: the principal's kill, the provider's key, the killed agent of
    // the client and the killed token.
    const testPart = (id: string) => id.replace(/[^A-Za-z0-9-]/g, '_');
    const states: Record<string, readonly [string, string]> = {
      'admin/agents': [`app-agents-state-${principal}`, 'Killed'],
      'admin/providers': [`app-providers-key-${provider}`, 'Set'],
      'admin/clients': [`app-clients-state-${testPart(grant!.agent)}`, 'Killed'],
      'admin/connector-tokens': [`app-tokens-state-${testPart(t.agent)}`, 'Killed'],
    };

    for (const size of SIZES) {
      for (const [path, row] of [
        ['admin/agents', `app-agents-principal-${principal}`],
        ['admin/providers', `app-providers-name-${provider}`],
        ['admin/clients', `app-clients-client-${client}`],
        ['admin/connector-tokens', `app-tokens-token-${tokenId}`],
      ] as const) {
        await frank.goto(appUrl(path, loginUrl()));
        await expect(frank.getByTestId(row)).toBeVisible();
        await resize(frank, size);
        await fits(frank, `${path} at ${size.width}`);
        const [state, pill] = states[path]!;
        await expect(frank.getByTestId(state).locator('.ds-pill'), `${path}: its state's pill`).toHaveText(pill);
        // The principal's roles wrap, all of them shown (the server sorts them).
        if (path === 'admin/agents') {
          await expect(frank.getByTestId('app-agents-table').locator('tr', { has: frank.getByTestId(`app-agents-principal-${principal}`) })).toContainText([...roles].sort().join(', '));
        }
      }
    }

    // A one-row table's menu is whole, all its items shown (the region clipped those under
    // the row): the principal's at 1280, and at 768 the token's and the kill's, whose buttons fold.
    await onlyRows(frank, '/admin/principals', (item) => item['name'] === principal);
    await onlyRows(frank, '/admin/kills', (item) => item['agent'] === p.id);
    await onlyRows(frank, '/admin/connector-tokens', (item) => item['id'] === tokenId);
    await onlyRows(frank, '/admin/providers', (item) => item['name'] === provider);
    for (const size of [SIZES[0], SIZES[3]]) {
      await frank.goto(appUrl('admin/agents', loginUrl()));
      await resize(frank, size);
      await expect(frank.getByTestId('app-agents-table').locator('tbody tr')).toHaveCount(1);
      await expect(frank.getByTestId('app-agents-kills-table').locator('tbody tr')).toHaveCount(1);
      const where = `admin/agents at ${size.width}`;
      await menuWhole(frank, `app-agents-actions-${principal}`, [`app-agents-menu-lift-${principal}`, `app-agents-roles-${principal}`, `app-agents-remove-${principal}`], where);
      if (size.width < 1024) await menuWhole(frank, `app-agents-kills-actions-${testPart(p.id)}`, ['app-agents-kills-menu-lift'], where);
      await frank.goto(appUrl('admin/providers', loginUrl()));
      await resize(frank, size);
      await expect(frank.getByTestId('app-providers-table').locator('tbody tr')).toHaveCount(1);
      await menuWhole(frank, `app-providers-actions-${testPart(provider)}`, [`app-providers-menu-change-${testPart(provider)}`, `app-providers-remove-${testPart(provider)}`], `admin/providers at ${size.width}`);
      if (size.width < 1024) {
        await frank.goto(appUrl('admin/connector-tokens', loginUrl()));
        await resize(frank, size);
        await expect(frank.getByTestId('app-tokens-table').locator('tbody tr')).toHaveCount(1);
        await menuWhole(frank, `app-tokens-actions-${testPart(t.agent)}`, [`app-tokens-menu-lift-${testPart(t.agent)}`, `app-tokens-menu-revoke-${tokenId}`], `admin/connector-tokens at ${size.width}`);
      }
    }
  } finally {
    // What it made goes, the principal's kill too (a kill outlives its agent).
    const gone: { status: number; text: string }[] = [];
    for (const agent of kills) gone.push(await call(frank, 'POST', `/admin/agents/${encodeURIComponent(agent)}/lift`));
    if (tokenId !== null) gone.push(await call(dave, 'DELETE', `/me/connector-tokens/${tokenId}`, undefined, { 'if-match': '*' }));
    gone.push(await call(frank, 'DELETE', `/admin/clients/${client}`, undefined, { 'if-match': '*' }));
    gone.push(await call(frank, 'DELETE', `/admin/providers/${provider}`, undefined, { 'if-match': '*' }));
    if (principalMade !== null) {
      gone.push(await call(frank, 'POST', `/admin/agents/${encodeURIComponent(principalMade.id)}/lift`));
      gone.push(await call(frank, 'DELETE', `/admin/principals/${principal}`, undefined, { 'if-match': principalMade.etag }));
    }
    for (const r of gone) expect.soft(r.status, r.text).toBeLessThan(300);
    await dave.context().close();
    await frank.context().close();
  }
});
