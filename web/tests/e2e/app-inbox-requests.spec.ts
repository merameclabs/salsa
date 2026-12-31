// An agent's request for a person (MCP's `request_human`) counted where the person looks,
// on the --dev server, whose browser is the dev user and whose agent
// is dev: the banner's Inbox counts a pending request beside the confirmations, its name says each
// count in words, and the tab's title starts with the count, on every route; the count goes when
// the request is handed back from its Inbox row, and when it expires. (The live-view test counts one
// taken in a watching tab: live-view.spec.ts.)
//
// Every test's confirmations and agent sessions are the dev user's, and the suite runs on several
// workers: this page sees only this test's own (`onlyMine`), so that it can ask exact counts. The
// filter is the test's, on the app's reads; what it keeps is the server's.

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { type Mine, holdAct, onlyMine, openInbox } from './app-inbox-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktops: Desktop[] = [];
let handles: string[] = [];
test.afterEach(async ({ page }) => {
  for (const handle of handles) await devMcp(page, 'session_close', { handle }).catch(() => {});
  await Promise.all(desktops.map((d) => d.done()));
  desktops = [];
  handles = [];
});

/** What the banner says waits: the badge, the Inbox link's name, and the tab's title. */
async function shows(page: Page, badge: string, name: string, title: string, timeout = 10_000): Promise<void> {
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText(badge, { timeout });
  await expect(page.getByTestId('app-nav-inbox')).toHaveAccessibleName(name);
  await expect(page).toHaveTitle(title);
}

/** The dev agent's request for a person on session `handle`: pending. */
async function ask(page: Page, handle: string, reason: string, timeoutMs?: number): Promise<void> {
  const asked = await devMcp(page, 'request_human', { handle, kind: 'captcha', reason, ...(timeoutMs === undefined ? {} : { timeout_ms: timeoutMs }) });
  expect(asked.isError, JSON.stringify(asked.sc)).toBe(false);
  expect((asked.sc['request'] as { state: string }).state).toBe('pending');
}

test("an agent's request counts in the banner's Inbox and the tab's title on every route, until it is handed back or expires @app", async ({ page }) => {
  test.setTimeout(120_000);
  const mine: Mine = { sessions: new Set(), approvals: new Set() };
  await onlyMine(page, mine);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  await shows(page, '', 'Inbox', 'Targets · Salsa');

  // The agent asks, on an SSH session of its own (nothing to watch): without a reload, the badge
  // counts it, the link's name says it, and the title has the count.
  const opened = await devMcp(page, 'session_open', { target: 'dev-ssh', open_key: `asks-${randomBytes(4).toString('hex')}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  mine.sessions.add(handle);
  await ask(page, handle, 'Solve the <b>CAPTCHA</b>');
  await shows(page, '1', 'Inbox 1 agent asks for you', '(1) Targets · Salsa');

  // On every route, from its deep link.
  for (const [path, heading] of [
    ['inbox', 'Inbox'],
    ['recordings', 'Recordings'],
    ['me/agents', 'Your agents'],
    ['preferences', 'Preferences'],
    ['admin/targets', 'Connections'],
    ['targets/dev-ssh', 'dev-ssh'],
    ['nothing/here', 'Not found'],
    ['', 'Targets'],
  ] as const) {
    await page.goto(appUrl(path));
    await expect(page.locator('main h1'), path).toHaveText(heading);
    await shows(page, '1', 'Inbox 1 agent asks for you', `(1) ${heading} · Salsa`);
  }

  // A confirmation waits too: the badge counts both, and the name says each.
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  const held = await holdAct(page, desk.target);
  handles.push(held.handle);
  mine.approvals.add(held.id);
  await shows(page, '2', 'Inbox 1 confirmation waits for you, 1 agent asks for you', '(2) Targets · Salsa');
  const declined = await page.request.post(`${salsaUrl()}/api/v1/me/approvals/${held.id}`, { data: { decision: 'decline' } });
  expect(declined.status()).toBe(200);
  await shows(page, '1', 'Inbox 1 agent asks for you', '(1) Targets · Salsa');

  // Handed back from its Inbox row (the request declined): the count goes.
  await openInbox(page);
  const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
  await expect(row.getByTestId('app-inbox-session-request')).toHaveText('The agent asks you to solve a CAPTCHA.');
  // What the badge counts has a card: who wants what of the person, the agent's words, and, with
  // nothing to watch, Hand back.
  const card = page.locator(`[data-testid="app-request"][data-handle="${handle}"]`);
  await expect(card.getByTestId('app-request-plain')).toHaveText('dev wants you to solve a CAPTCHA on dev-ssh');
  await expect(card.getByTestId('app-request-reason')).toHaveText('Solve the <b>CAPTCHA</b>');
  await expect(card.getByTestId('app-request-hand-back')).toBeVisible();
  await row.getByTestId('app-inbox-session-hand-back').click();
  await expect(card).toHaveCount(0);
  await expect(row.getByTestId('app-inbox-session-request')).toHaveCount(0);
  await shows(page, '', 'Inbox', 'Inbox · Salsa');

  // Asked again, for 10 s (the least): counted, then gone when it expires, with no one's act.
  await ask(page, handle, 'Type the code we sent', 10_000);
  await shows(page, '1', 'Inbox 1 agent asks for you', '(1) Inbox · Salsa');
  await shows(page, '', 'Inbox', 'Inbox · Salsa', 20_000);
});
