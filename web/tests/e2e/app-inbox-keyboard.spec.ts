// The inbox and a confirmation from the keyboard alone, on the --dev
// server: Tab reaches the banner's Inbox, whose Enter opens the inbox with the focus on its heading;
// Tab reaches a held act's Confirm, whose Enter decides it, and the focus stays in the list (the
// next card's Confirm, or the list's heading); Tab reaches a session's Watch, whose Enter opens it.
// On a confirmation's own page Tab reaches Decline, and Space declines it, the focus on its state.
// Every control shows its ring. A card, a row or a page's buttons that go while they have the focus
// (decided elsewhere, a session ended) pass it on: other tests' cards come and go in the same list,
// so this is what keeps a person on the keyboard in their place.
//
// Other tests' confirmations are the dev user's too: the keys decide only this test's card.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, focused, headingFocused, panel, panelOpen, ringed, tabTo } from './app-helpers.ts';
import { holdAct } from './app-inbox-helpers.ts';
import { devMcp, onlyRunsOn } from './app-runs-helpers.ts';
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

/** Tab until the focus is on control `testId` inside the element that `inside` selects, at most
 * `limit` times; it shows its ring. */
async function tabToIn(page: Page, inside: string, testId: string, back = false, limit = 80): Promise<void> {
  for (let k = 0; k < limit; k += 1) {
    await page.keyboard.press(back ? 'Shift+Tab' : 'Tab');
    const there = await page.evaluate(
      ([sel, id]) => {
        const e = document.activeElement as HTMLElement | null;
        return e?.dataset['testid'] === id && e.closest(sel) !== null;
      },
      [inside, testId] as const,
    );
    if (there) {
      await ringed(page);
      return;
    }
  }
  throw new Error(`${testId} in ${inside} never took the focus`);
}

test('the inbox from the keyboard: Inbox, a held act confirmed, and a session watched @app', async ({ page }) => {
  test.setTimeout(150_000);
  const keys = page.keyboard;
  const prod = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  const plain = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(prod, plain);
  // This test's alone: each card and run other tests left on home is more stops before the banner.
  await onlyRunsOn(page, new Set([prod.target, plain.target]), new Set());
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const held = await holdAct(page, prod.target);
  handles.push(held.handle);
  const opened = await devMcp(page, 'session_open', { target: plain.target, open_key: `inbox-keys-${Date.now()}` });
  const watched = opened.sc['handle'] as string;
  handles.push(watched);
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText(/^[1-9]/, { timeout: 10_000 });

  // The banner's Inbox.
  await tabTo(page, 'app-nav-inbox');
  await keys.press('Enter');
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  await headingFocused(page);
  const mine = `[data-testid="app-confirm"][data-id="${held.id}"]`;
  await expect(page.locator(mine)).toBeVisible();

  // Its Confirm, then Enter: decided, and the focus stays in the list.
  await tabToIn(page, mine, 'app-confirm-yes');
  await keys.press('Enter');
  await expect(page.getByTestId('app-inbox-status')).toHaveText(`Confirmed: use the mouse on ${prod.target}.`);
  await expect(page.locator(mine)).toHaveCount(0);
  await expect
    .poll(() => page.evaluate(() => {
      const e = document.activeElement as HTMLElement | null;
      return e?.id === 'app-inbox-confirms-heading' || e?.dataset['testid'] === 'app-confirm-yes';
    }))
    .toBe(true);
  const ran = await devMcp(page, 'act', held.act);
  expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);

  // A session's Watch, then Enter: its tab, watching.
  const row = `tr:has([data-testid="app-inbox-session-${watched}"])`;
  await expect(page.locator(row)).toBeVisible({ timeout: 10_000 });
  await tabToIn(page, row, 'app-inbox-session-watch');
  await keys.press('Enter');
  await panelOpen(panel(page, `join.${watched}`));
});

test("a confirmation's own page from the keyboard: Decline with Space, the focus on its state @app", async ({ page }) => {
  test.setTimeout(120_000);
  const keys = page.keyboard;
  const prod = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(prod);
  await page.goto(appUrl());
  const held = await holdAct(page, prod.target);
  handles.push(held.handle);
  await page.goto(held.url);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('It waits for you.');
  await headingFocused(page);
  await tabTo(page, 'app-confirm-yes');
  await tabTo(page, 'app-confirm-no');
  await keys.press('Space');
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.');
  await expect(page.getByTestId('app-confirm-state')).toBeFocused();
  expect(await focused(page)).toBe('app-confirm-state');
  // On to the inbox from the page's link.
  await tabTo(page, 'app-confirm-inbox');
  await keys.press('Enter');
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  await headingFocused(page);
});

/** What has the focus inside the section `testId`: its test id, else its id; or `outside`. */
function focusIn(page: Page, testId: string): Promise<string> {
  return page.evaluate((id) => {
    const e = document.activeElement as HTMLElement | null;
    if (e === null || e.closest(`[data-testid="${id}"]`) === null) return `outside (${e?.tagName ?? 'none'})`;
    return e.dataset['testid'] ?? e.id;
  }, testId);
}

/** Declines confirmation `id` from elsewhere: the API, not this page. */
async function declineElsewhere(page: Page, id: string): Promise<void> {
  const r = await page.request.post(`${salsaUrl()}/api/v1/me/approvals/${id}`, { data: { decision: 'decline' } });
  expect(r.status()).toBe(200);
}

test('a card or a row that goes while it has the focus passes it on, and so do the buttons on its own page @app', async ({ page }) => {
  test.setTimeout(150_000);
  const prod = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  const plain = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(prod, plain);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const first = await holdAct(page, prod.target);
  const second = await holdAct(page, prod.target, 310, 210);
  handles.push(first.handle, second.handle);
  const opened = await devMcp(page, 'session_open', { target: plain.target, open_key: `inbox-gone-${Date.now()}` });
  const watched = opened.sc['handle'] as string;
  handles.push(watched);
  await page.goto(appUrl('inbox'));
  await expect(page.getByTestId('app-inbox')).toBeVisible();

  // A card decided elsewhere while its Confirm has the focus: a card's Confirm has it next (this
  // test's second card is still there).
  const gone = `[data-testid="app-confirm"][data-id="${first.id}"]`;
  await expect(page.locator(gone)).toBeVisible({ timeout: 10_000 });
  await tabToIn(page, gone, 'app-confirm-yes');
  await declineElsewhere(page, first.id);
  await expect(page.locator(gone)).toHaveCount(0, { timeout: 10_000 });
  await expect.poll(() => focusIn(page, 'app-inbox-confirms')).toBe('app-confirm-yes');

  // A session that ends while its Watch has the focus: the next row's first control, else the
  // heading. The next row may be another test's session, paused: its Hand back comes before its Watch.
  const row = `tr:has([data-testid="app-inbox-session-${watched}"])`;
  await expect(page.locator(row)).toBeVisible({ timeout: 10_000 });
  await tabToIn(page, row, 'app-inbox-session-watch');
  const closed = await devMcp(page, 'session_close', { handle: watched });
  expect(closed.isError, JSON.stringify(closed.sc)).toBe(false);
  await expect(page.locator(row)).toHaveCount(0, { timeout: 15_000 });
  await expect.poll(() => focusIn(page, 'app-inbox-sessions')).toMatch(/^(app-inbox-session-(watch|pause|hand-back)|app-inbox-sessions-heading)$/);

  // Its own page: decided elsewhere while its Confirm has the focus, the focus on its state.
  await page.goto(second.url);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('It waits for you.');
  await tabTo(page, 'app-confirm-yes');
  await declineElsewhere(page, second.id);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.', { timeout: 10_000 });
  await expect(page.getByTestId('app-confirm-state')).toBeFocused();
});

test("home's last card, decided elsewhere while its Confirm has the focus, gives it to Needs you, which stays until the person leaves it @app", async ({ page }) => {
  test.setTimeout(90_000);
  const prod = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(prod);
  await onlyRunsOn(page, new Set([prod.target]), new Set());
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const held = await holdAct(page, prod.target);
  handles.push(held.handle);
  const mine = `[data-testid="app-home-now"] [data-testid="app-confirm"][data-id="${held.id}"]`;
  await expect(page.locator(mine)).toBeVisible({ timeout: 10_000 });
  await tabToIn(page, mine, 'app-confirm-yes');
  await declineElsewhere(page, held.id);
  await expect(page.locator(mine)).toHaveCount(0, { timeout: 10_000 });
  await expect.poll(() => focusIn(page, 'app-home-now')).toBe('app-home-now-heading');
  await expect(page.getByTestId('app-home-now').getByTestId('app-home-needs-empty')).toBeVisible();
  // Once they leave it, it goes, and the focus is where they sent it.
  await page.keyboard.press('Shift+Tab');
  await expect(page.getByTestId('app-home-now')).toHaveCount(0, { timeout: 10_000 });
  await expect(page.getByTestId('app-user-menu')).toBeFocused();
});
