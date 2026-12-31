// The app's navigation is at the side of the page.
//
// - At 1280 × 800 an admin sees every place, in three groups (their work, Oversight and Administration), each
//   with an icon and its name; the current one is marked by more than its colour; Inbox's count is
//   a badge, its name says it in words, and a count that rises is said in a live region.
// - Its button collapses it to its icons (each name then the link's tooltip, and still its
//   accessible name). The choice is kept across a reload, and the page never shows the other form
//   first. A session starts collapsed, and what is chosen there is kept for sessions alone.
// - At 768 × 1024 it is the icons, every place one click away, and its button opens the whole
//   navigation over the page; at 375 × 740 it is a bar whose menu button opens it.
// - Its button is in the one place in every form, so a second press where the first was undoes it.
// - A skip link, the first thing Tab reaches, goes to the view's heading; a page with no user yet
//   has Salsa's mark and no navigation.
// - axe finds nothing in any of its forms, in either theme.

import { type Page, expect, test } from '@playwright/test';

import { appSignOut, appSignedIn, appUrl, axeViolations, focused, headingFocused, insideWindow, noSidewaysScroll, ringed, sessionOpen, themed } from './app-helpers.ts';
import { addVirtualAuthenticator, loginUrl, stubWaiting } from './helpers.ts';

const WORK = ['targets', 'runs', 'inbox', 'recordings', 'skills'] as const;
const OVERSIGHT = ['live', 'audit'] as const;
const ADMIN = ['admin', 'users', 'agents', 'nodes', 'operations'] as const;
const NAMES: Record<string, string> = {
  targets: 'Targets',
  runs: 'Runs',
  inbox: 'Inbox',
  recordings: 'Recordings',
  skills: 'Skills',
  live: 'Live sessions',
  audit: 'Audit log',
  admin: 'Connections',
  users: 'Users',
  agents: 'Agents',
  nodes: 'Nodes',
  operations: 'Operations',
};

const shell = (page: Page) => page.getByTestId('app-shell');
const toggle = (page: Page) => page.getByTestId('app-nav-toggle');
const place = (page: Page, id: string) => page.getByTestId(`app-nav-${id}`);

/** A pending confirmation of a command on dev-ssh. */
function approval(id: string): Record<string, unknown> {
  return {
    id, status: 'pending', agent: { id: 'ag-1', kind: 'dev', name: 'dev' }, target: 'dev-ssh', tags: [], action: 'shell.run',
    command: 'uptime', window: null, path: null, signal: null, secret_ref: null, shell: null, workdir: null, env: null, justification: null,
    policies: [], grace_until: null, created_at: '2026-11-29T10:00:00Z', expires_at: '2099-01-01T00:00:00Z', decided_at: null, screen: null, safety_checks: null, writes: null,
    hold: 'confirm', user: 'the dev user', may_decide: true,
  };
}

/** What waits for the person, as the page reads it: `n` pending confirmations, and no agent's
 * request or run, whatever the server has (other tests make them for the same user). The shell
 * counts them; home's Needs you draws them. */
async function confirmations(page: Page, n: () => number): Promise<void> {
  // Whole confirmations, as the server gives them: home draws them in Needs you.
  await stubWaiting(page, () => ({ approvals: Array.from({ length: n() }, (_, i) => approval(`ap-${i}`)) }));
}

/** The width of the navigation's column, in CSS px. */
async function sideWidth(page: Page): Promise<number> {
  return Math.round((await page.locator('header.shell-banner').boundingBox())?.width ?? 0);
}

/** Records every form (`data-nav`) the shell has from the page's first render on. */
async function recordForms(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const seen: (string | null)[] = [];
    (window as unknown as { __salsaNavForms: (string | null)[] }).__salsaNavForms = seen;
    const look = () => {
      const root = document.querySelector('[data-testid="app-shell"]');
      if (root === null) return;
      const form = root.getAttribute('data-nav');
      if (seen.at(-1) !== form) seen.push(form);
    };
    new MutationObserver(look).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ['data-nav'] });
  });
}

const formsSeen = (page: Page) => page.evaluate(() => (window as unknown as { __salsaNavForms: (string | null)[] }).__salsaNavForms);

test('an admin sees every place at the side, grouped, with icons and counts; someone else has neither Oversight nor Administration @app', async ({ browser }) => {
  test.setTimeout(60_000);
  const viewport = { width: 1280, height: 800 };
  const frank = await appSignedIn(browser, 'frank@example.test', '', { viewport });
  let waiting = 2;
  await confirmations(frank, () => waiting);
  await frank.reload();
  await expect(frank.getByTestId('app-user-menu')).toHaveText('frank@example.test');
  await expect(shell(frank)).toHaveAttribute('data-layout', 'wide');
  await expect(shell(frank)).toHaveAttribute('data-nav', 'full');

  // One navigation landmark, named as before, inside the banner beside `main`; Salsa's mark at
  // its head and the user's menu at its foot.
  const nav = frank.getByRole('navigation', { name: 'Main' });
  await expect(nav).toHaveCount(1);
  const side = await frank.locator('header.shell-banner').boundingBox();
  const main = await frank.getByTestId('app-main').boundingBox();
  expect(side!.x).toBe(0);
  expect(side!.height).toBe(viewport.height);
  expect(main!.x).toBeGreaterThanOrEqual(side!.x + side!.width);
  const home = await frank.getByTestId('app-nav-home').boundingBox();
  const menu = await frank.getByTestId('app-user-menu').boundingBox();
  const navBox = await nav.boundingBox();
  expect(home!.y + home!.height).toBeLessThanOrEqual(navBox!.y);
  expect(menu!.y).toBeGreaterThanOrEqual(navBox!.y + navBox!.height);
  await expect(frank.getByTestId('app-nav-home')).toHaveAccessibleName('Salsa, home');
  await expect(frank.getByTestId('app-nav-home').locator('svg')).toBeVisible();

  // The three groups, in order: the person's work, then Oversight and Administration, each with
  // its name.
  const ids = (list: string) => frank.getByTestId(list).locator('a').evaluateAll((links) => links.map((a) => (a as HTMLElement).dataset['testid']));
  expect(await ids('app-nav-work')).toEqual(WORK.map((id) => `app-nav-${id}`));
  expect(await ids('app-nav-oversight')).toEqual(OVERSIGHT.map((id) => `app-nav-${id}`));
  expect(await ids('app-nav-administration')).toEqual(ADMIN.map((id) => `app-nav-${id}`));
  expect(await nav.locator('a').evaluateAll((links) => links.map((a) => (a as HTMLElement).dataset['testid']))).toEqual(
    [...WORK, ...OVERSIGHT, ...ADMIN].map((id) => `app-nav-${id}`),
  );
  for (const name of ['Oversight', 'Administration']) {
    await expect(frank.getByRole('list', { name })).toHaveCount(1);
    await expect(nav.getByText(name, { exact: true })).toBeVisible();
  }
  // Each place: an icon (hidden from a screen reader) and its name, seen, inside the window.
  for (const id of [...WORK, ...OVERSIGHT, ...ADMIN]) {
    const link = place(frank, id);
    await expect(link.locator('svg[aria-hidden="true"]')).toBeVisible();
    await expect(link.getByText(NAMES[id]!, { exact: true })).toBeVisible();
    await expect(link).not.toHaveAttribute('title');
  }
  await insideWindow(frank, [...WORK, ...OVERSIGHT, ...ADMIN].map((id) => `app-nav-${id}`));
  await noSidewaysScroll(frank);

  // The current place is marked by more than its colour: a bar at its edge and a stronger weight.
  const marks = (id: string) =>
    place(frank, id).evaluate((a) => ({ bar: getComputedStyle(a, '::before').content !== 'none', weight: getComputedStyle(a).fontWeight }));
  await expect(place(frank, 'targets')).toHaveAttribute('aria-current', 'page');
  expect(await marks('targets')).toEqual({ bar: true, weight: '600' });
  expect(await marks('runs')).toEqual({ bar: false, weight: '500' });

  // Inbox's count is a badge, and the link's name says it in words; Runs' badge is there, empty.
  await expect(frank.getByTestId('app-nav-inbox-badge')).toHaveText('2');
  await expect(frank.getByTestId('app-nav-inbox-badge')).toBeVisible();
  await expect(place(frank, 'inbox')).toHaveAccessibleName('Inbox 2 confirmations wait for you');
  await expect(frank.getByTestId('app-nav-runs-badge')).toHaveText('');
  await expect(place(frank, 'runs')).toHaveAccessibleName('Runs');
  // The first read says nothing; a count that rises is said, politely; one that falls isn't.
  const said = frank.getByTestId('app-nav-said');
  await expect(said).toHaveAttribute('role', 'status');
  await expect(said).toHaveText('');
  const width = await sideWidth(frank);
  waiting = 3;
  await expect(said).toHaveText('3 confirmations wait for you', { timeout: 10_000 });
  await expect(frank.getByTestId('app-nav-inbox-badge')).toHaveText('3');
  // The badge's box is one size, so nothing moved.
  expect(await sideWidth(frank)).toBe(width);
  waiting = 1;
  await expect(frank.getByTestId('app-nav-inbox-badge')).toHaveText('1', { timeout: 10_000 });
  await expect(said).toHaveText('');

  // A place is one click: the audit log, the focus on its heading, and it is the current one.
  await place(frank, 'audit').click();
  await expect(frank.getByTestId('app-audit')).toBeVisible();
  await headingFocused(frank);
  await expect(place(frank, 'audit')).toHaveAttribute('aria-current', 'page');
  await expect(place(frank, 'targets')).not.toHaveAttribute('aria-current', 'page');
  await frank.context().close();

  // Someone who is no admin and no auditor: their work alone.
  const alice = await appSignedIn(browser, 'alice@example.test', '', { viewport });
  await expect(alice.getByTestId('salsa-targets-list')).toBeVisible();
  expect(await alice.getByTestId('app-nav-work').locator('a').count()).toBe(WORK.length);
  for (const [list, name] of [['app-nav-oversight', 'Oversight'], ['app-nav-administration', 'Administration']] as const) {
    await expect(alice.getByTestId(list)).toHaveCount(0);
    await expect(alice.getByRole('navigation', { name: 'Main' }).getByText(name, { exact: true })).toHaveCount(0);
  }
  await alice.context().close();
});

test("a section's own address opens the page its navigation's item opens; /app/admin is not found for someone with no admin page @app", async ({ browser }) => {
  test.setTimeout(60_000);
  const frank = await appSignedIn(browser, 'frank@example.test');
  await frank.goto(appUrl('admin', loginUrl()));
  // An admin: the admin's first page, the address bar too, as Connections' item opens it.
  await expect(frank).toHaveURL(appUrl('admin/targets', loginUrl()));
  await expect(frank.getByTestId('app-admin-targets')).toBeVisible();
  await expect(place(frank, 'admin')).toHaveAttribute('href', '/app/admin/targets');
  await expect(place(frank, 'admin')).toHaveAttribute('aria-current', 'page');
  // The targets' (with its last `/` too), and the sections a target's session, a confirmation and a
  // consent page are under.
  const sections = [
    ['targets', '', 'app-home', 'targets'],
    ['targets/', '', 'app-home', 'targets'],
    ['sessions', '', 'app-home', 'targets'],
    ['confirmations', 'inbox', 'app-inbox', 'inbox'],
    ['consent', 'me/agents', 'app-mine', null],
    ['me', 'me/agents', 'app-mine', null],
    ['admin/', 'admin/targets', 'app-admin-targets', 'admin'],
  ] as const;
  for (const [from, to, view, item] of sections) {
    await frank.goto(appUrl(from, loginUrl()));
    await expect(frank).toHaveURL(appUrl(to, loginUrl()));
    await expect(frank.getByTestId(view)).toBeVisible();
    if (item !== null) await expect(place(frank, item)).toHaveAttribute('aria-current', 'page');
  }
  await frank.context().close();

  // Someone with no admin page: /app/admin is not found, and stays where it is; the targets' still opens home.
  const alice = await appSignedIn(browser, 'alice@example.test');
  await alice.goto(appUrl('targets', loginUrl()));
  await expect(alice).toHaveURL(appUrl('', loginUrl()));
  await expect(alice.getByTestId('salsa-targets-list')).toBeVisible();
  await alice.goto(appUrl('admin', loginUrl()));
  await expect(alice.getByTestId('app-not-found')).toBeVisible();
  await expect(alice).toHaveURL(appUrl('admin', loginUrl()));
  await alice.context().close();

  // Signed out: the admin's first page's sign-in, which comes back to it.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const out = await context.newPage();
  await out.goto(appUrl('admin', loginUrl()));
  await expect(out.getByTestId('app-sign-in')).toBeVisible();
  await expect(out).toHaveURL(appUrl(`sign-in?return_to=${encodeURIComponent('/app/admin/targets')}`, loginUrl()));
  await context.close();
});

test('what the live region said goes at sign-out: signed in again in the same page, it says nothing @app', async ({ browser }) => {
  test.setTimeout(60_000);
  // carol, with a passkey: the one sign-in that loads no page, so the app keeps what it has. (Her
  // passkeys pile up as alice's do in passkeys.spec.ts; nothing reads them.)
  const page = await appSignedIn(browser, 'carol@example.test', 'preferences');
  await addVirtualAuthenticator(page);
  let waiting = 1;
  await confirmations(page, () => waiting);
  await page.reload();
  await expect(page.getByTestId('app-passkeys-list').or(page.getByTestId('app-passkeys-empty'))).toBeVisible();
  await page.getByTestId('app-passkey-add').click();
  await expect(page.getByTestId('app-passkeys-status')).toHaveText('Added a passkey.');
  // A count rises, and is said.
  const said = page.getByTestId('app-nav-said');
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText('1');
  await expect(said).toHaveText('');
  waiting = 2;
  await expect(said).toHaveText('2 confirmations wait for you', { timeout: 10_000 });
  // Signed out: no navigation, and no live region.
  await appSignOut(page);
  await expect(said).toHaveCount(0);
  // Signed in here again: the first read's count is in the badge, and nothing is said of it,
  // nor what was said to the person before.
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page.getByTestId('app-user-menu')).toHaveText('carol@example.test');
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText('2', { timeout: 10_000 });
  await expect(said).toHaveText('');
  await page.context().close();
});

test('the navigation collapses to its icons, and the choice is kept across a reload with no flash @app', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  // Each place's name is checked whole: Runs' and the Inbox's carry what waits, which other tests
  // make for the same user meanwhile (a run waiting for a confirmation named Runs "Runs 1 run needs you").
  await confirmations(page, () => 0);
  await recordForms(page);
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  expect(await formsSeen(page)).toEqual(['full']);
  expect(await page.evaluate(() => localStorage.getItem('salsa.nav'))).toBeNull();
  const whole = await sideWidth(page);
  const mainWhole = (await page.getByTestId('app-main').boundingBox())!.width;

  // The button, from the keyboard: it says what it does, and keeps the focus.
  const button = toggle(page);
  await expect(button).toHaveAccessibleName('Collapse navigation');
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  await expect(button).toHaveAttribute('aria-controls', 'app-nav-panel');
  await button.focus();
  await page.keyboard.press('Enter');
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
  await expect(button).toBeFocused();
  await ringed(page);
  await expect(button).toHaveAccessibleName('Expand navigation');
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(button).toHaveAttribute('title', 'Expand navigation');
  expect(await page.evaluate(() => localStorage.getItem('salsa.nav'))).toBe('collapsed');

  // Its icons alone: narrower, the page wider by as much; each name unseen, but the link's
  // accessible name still, and its tooltip.
  const rail = await sideWidth(page);
  expect(rail).toBeLessThan(80);
  expect((await page.getByTestId('app-main').boundingBox())!.width).toBe(mainWhole + whole - rail);
  for (const id of [...WORK, ...OVERSIGHT, ...ADMIN]) {
    const link = place(page, id);
    await expect(link.locator('svg')).toBeVisible();
    await expect(link).toHaveAccessibleName(NAMES[id]!);
    await expect(link).toHaveAttribute('title', NAMES[id]!);
    const name = await link.getByText(NAMES[id]!, { exact: true }).boundingBox();
    expect(name!.width, `${id}'s name is out of sight`).toBeLessThanOrEqual(1);
    const box = await link.boundingBox();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(rail);
  }
  await expect(page.getByTestId('app-nav-home')).toHaveAccessibleName('Salsa, home');
  await expect(page.getByTestId('app-user-menu')).toHaveText('dev (dev mode)');
  await expect(page.getByTestId('app-user-menu')).toHaveAttribute('title', 'dev (dev mode)');
  await expect(place(page, 'targets')).toHaveAttribute('aria-current', 'page');
  await noSidewaysScroll(page);
  // Neither the navigation nor the page scrolls for it.
  expect(await page.locator('nav.shell-nav').evaluate((n) => n.scrollWidth <= n.clientWidth)).toBe(true);

  // The user's menu opens inside the window, above its button at the navigation's foot.
  await page.getByTestId('app-user-menu').click();
  const list = await page.getByTestId('app-user-menu-list').boundingBox();
  expect(list!.y).toBeGreaterThanOrEqual(0);
  expect(list!.y + list!.height).toBeLessThanOrEqual(800);
  await insideWindow(page, ['app-menu-theme-light', 'app-menu-preferences']);
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('app-user-menu')).toBeFocused();

  // A place is still one click.
  await place(page, 'recordings').click();
  await expect(page.getByTestId('app-recordings')).toBeVisible();
  await headingFocused(page);
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');

  // Kept across a reload: collapsed from the first render, never whole first.
  await page.reload();
  await expect(page.getByTestId('app-recordings')).toBeVisible();
  await expect(page.getByTestId('app-user-menu')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
  expect(await formsSeen(page)).toEqual(['rail']);
  expect(await sideWidth(page)).toBe(rail);

  // Expanded again, with a click: kept too.
  await toggle(page).click();
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  await expect(toggle(page)).toBeFocused();
  expect(await page.evaluate(() => localStorage.getItem('salsa.nav'))).toBe('expanded');
  expect(await sideWidth(page)).toBe(whole);
  await page.reload();
  await expect(page.getByTestId('app-user-menu')).toBeVisible();
  expect(await formsSeen(page)).toEqual(['full']);
});

test('in a session the navigation starts collapsed, and what is chosen there is kept for sessions alone @app', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  const whole = await sideWidth(page);

  // A session: collapsed, with nothing chosen; Sessions is the current place, with its count.
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
  expect(await sideWidth(page)).toBeLessThan(80);
  await expect(place(page, 'sessions')).toHaveText('Sessions (1)');
  await expect(place(page, 'sessions')).toHaveAttribute('aria-current', 'page');
  await expect(place(page, 'sessions')).toHaveAttribute('title', 'Sessions (1)');
  expect(await page.evaluate(() => [localStorage.getItem('salsa.nav'), localStorage.getItem('salsa.nav.session')])).toEqual([null, null]);
  await noSidewaysScroll(page);
  // Every place fits at this height, Sessions among them: the navigation doesn't scroll.
  expect(await page.locator('nav.shell-nav').evaluate((n) => n.scrollHeight <= n.clientHeight)).toBe(true);

  // The pages are whole still; back in the session, collapsed.
  await place(page, 'targets').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  expect(await sideWidth(page)).toBe(whole);
  await place(page, 'sessions').click();
  await expect(page.getByTestId('app-session')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');

  // Expanded in the session: kept for sessions, across a reload; the pages' choice is untouched.
  await toggle(page).click();
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  await expect(toggle(page)).toBeFocused();
  expect(await page.evaluate(() => [localStorage.getItem('salsa.nav'), localStorage.getItem('salsa.nav.session')])).toEqual([null, 'expanded']);
  await sessionOpen(page);
  await page.reload();
  await sessionOpen(page);
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  // Collapsed on a page: the session's stays expanded.
  await place(page, 'targets').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await toggle(page).click();
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
  expect(await page.evaluate(() => [localStorage.getItem('salsa.nav'), localStorage.getItem('salsa.nav.session')])).toEqual(['collapsed', 'expanded']);
  await place(page, 'sessions').click();
  await expect(page.getByTestId('app-session')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
});

test("at a tablet's width the navigation is its icons, every place one click away, and its button opens it over the page @app", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 1024 });
  // Each place's name is checked whole, Runs' and the Inbox's without what other tests make wait.
  await confirmations(page, () => 0);
  // A choice made in a wide window doesn't hold here.
  await page.addInitScript(() => localStorage.setItem('salsa.nav', 'expanded'));
  await recordForms(page);
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-layout', 'narrow');
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
  expect(await formsSeen(page)).toEqual(['rail']);
  const rail = await sideWidth(page);
  expect(rail).toBeLessThan(80);
  const main = (await page.getByTestId('app-main').boundingBox())!;
  expect(main.x).toBe(rail);
  await noSidewaysScroll(page);

  // Every place is there, and one click away.
  for (const id of [...WORK, ...OVERSIGHT, ...ADMIN]) {
    await expect(place(page, id)).toBeVisible();
    await expect(place(page, id)).toHaveAccessibleName(NAMES[id]!);
  }
  for (const [id, view] of [['audit', 'app-audit'], ['inbox', 'app-inbox'], ['agents', 'app-admin-agents'], ['targets', 'app-home']] as const) {
    await place(page, id).click();
    await expect(page.getByTestId(view)).toBeVisible();
    await headingFocused(page);
    await expect(place(page, id)).toHaveAttribute('aria-current', 'page');
    await noSidewaysScroll(page);
  }

  // The button opens the whole navigation over the page: the page doesn't move, and nothing is kept.
  const button = toggle(page);
  await expect(button).toHaveAccessibleName('Expand navigation');
  await button.focus();
  await page.keyboard.press('Enter');
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  await expect(shell(page)).toHaveAttribute('data-over', '');
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  await expect(button).toBeFocused();
  expect(await sideWidth(page)).toBeGreaterThan(180);
  expect((await page.getByTestId('app-main').boundingBox())!.x).toBe(rail);
  for (const id of [...WORK, ...OVERSIGHT, ...ADMIN]) await expect(place(page, id).getByText(NAMES[id]!, { exact: true })).toBeVisible();
  expect(await page.evaluate(() => localStorage.getItem('salsa.nav'))).toBe('expanded');
  await noSidewaysScroll(page);
  // Escape closes it, the focus on its button.
  // From the button, the mark after it in the head, the palette's Search,
  // then the first place.
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe('app-nav-home');
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe('app-nav-search');
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe('app-nav-targets');
  await page.keyboard.press('Escape');
  await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
  await expect(shell(page)).not.toHaveAttribute('data-over');
  await expect(button).toBeFocused();
  // Open, a press on the page closes it; open, the focus leaving it for the page closes it.
  await button.click();
  await expect(shell(page)).toHaveAttribute('data-over', '');
  await page.locator('main h1').click();
  await expect(shell(page)).not.toHaveAttribute('data-over');
  await button.click();
  await expect(shell(page)).toHaveAttribute('data-over', '');
  await page.getByTestId('app-user-menu').focus();
  await page.keyboard.press('Tab');
  await expect(shell(page)).not.toHaveAttribute('data-over');
  expect(await page.evaluate(() => document.querySelector('main')!.contains(document.activeElement))).toBe(true);
  // Open, a place: it goes there and closes; the current place's link closes it too.
  await button.click();
  await place(page, 'runs').click();
  await expect(page.getByTestId('app-runs')).toBeVisible();
  await headingFocused(page);
  await expect(shell(page)).not.toHaveAttribute('data-over');
  await button.click();
  await expect(shell(page)).toHaveAttribute('data-over', '');
  await place(page, 'runs').click();
  await expect(shell(page)).not.toHaveAttribute('data-over');
  await expect(page.getByTestId('app-runs')).toBeVisible();
});

/** Presses the navigation's button twice with the mouse where it was first, never moving the
 * pointer: the button is under it the second time too, in the other form, so the two presses
 * leave the page as it was. */
async function twiceInOnePlace(page: Page, form: string, other: string): Promise<void> {
  await expect(shell(page)).toHaveAttribute('data-nav', form);
  const at = (await toggle(page).boundingBox())!;
  const x = at.x + at.width / 2;
  const y = at.y + at.height / 2;
  await page.mouse.click(x, y);
  await expect(shell(page)).toHaveAttribute('data-nav', other);
  expect(await toggle(page).boundingBox()).toEqual(at);
  expect(await page.evaluate(([px, py]) => document.elementFromPoint(px!, py!)?.closest('button')?.dataset['testid'], [x, y])).toBe('app-nav-toggle');
  await page.mouse.click(x, y);
  await expect(shell(page)).toHaveAttribute('data-nav', form);
  expect(await toggle(page).boundingBox()).toEqual(at);
}

test('the button stays under the pointer: pressed twice where it was, the navigation and the page are as they were @app', async ({ page }) => {
  // In a narrow window it opens over the page and closes again; a form half filled in is left alone.
  await page.setViewportSize({ width: 768, height: 1024 });
  await page.goto(appUrl('admin/targets/new'));
  await page.getByTestId('admin-field-name').fill('half-filled');
  await twiceInOnePlace(page, 'rail', 'full');
  await expect(shell(page)).not.toHaveAttribute('data-over');
  expect(new URL(page.url()).pathname).toBe('/app/admin/targets/new');
  await expect(page.getByTestId('admin-field-name')).toHaveValue('half-filled');

  // In a wide window, a page's: collapsed and expanded again, then expanded and collapsed again.
  await page.setViewportSize({ width: 1280, height: 800 });
  await twiceInOnePlace(page, 'full', 'rail');
  await toggle(page).click();
  await twiceInOnePlace(page, 'rail', 'full');
  expect(new URL(page.url()).pathname).toBe('/app/admin/targets/new');
  await expect(page.getByTestId('admin-field-name')).toHaveValue('half-filled');
  await toggle(page).click();

  // In a session, which starts collapsed: expanded and collapsed again, still in the session.
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  await twiceInOnePlace(page, 'rail', 'full');
  await expect(page.getByTestId('app-session')).toBeVisible();
  await sessionOpen(page);
});

test("at a phone's width what waits for the person comes before the search in the Tab order @app", async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 740 });
  await confirmations(page, () => 1);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-nav-waits')).toHaveText('1 confirmation waits for you');
  await toggle(page).focus();
  await page.keyboard.press('Enter');
  await expect(toggle(page)).toHaveAttribute('aria-expanded', 'true');
  for (const next of ['app-nav-home', 'app-nav-waits', 'app-nav-search', 'app-nav-targets']) {
    await page.keyboard.press('Tab');
    expect(await focused(page)).toBe(next);
    await ringed(page);
  }
  // Its Enter goes to what waits.
  await page.getByTestId('app-nav-waits').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-inbox')).toBeVisible();
});

test("at a phone's width a menu button opens the navigation over the page @app", async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 740 });
  await confirmations(page, () => 0);
  await page.goto(appUrl());
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  await expect(shell(page)).toHaveAttribute('data-layout', 'phone');
  // A bar across the top: the mark, and the menu button; the places aren't shown.
  const bar = (await page.locator('header.shell-banner').boundingBox())!;
  expect(bar.width).toBe(375);
  expect(bar.height).toBeLessThan(64);
  const main = (await page.getByTestId('app-main').boundingBox())!;
  expect(main.x).toBe(0);
  expect(main.y).toBe(bar.height);
  await expect(page.getByTestId('app-nav-home')).toBeVisible();
  const button = toggle(page);
  await expect(button).toBeVisible();
  await expect(button).toHaveAccessibleName('Navigation');
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  for (const id of [...WORK, ...OVERSIGHT, ...ADMIN]) await expect(place(page, id)).toBeHidden();
  await expect(page.getByTestId('app-user-menu')).toBeHidden();
  await noSidewaysScroll(page);

  // It opens the navigation over the page: every place with its name, and the user's menu.
  await button.click();
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  for (const id of [...WORK, ...OVERSIGHT, ...ADMIN]) await expect(place(page, id).getByText(NAMES[id]!, { exact: true })).toBeVisible();
  await expect(page.getByTestId('app-user-menu')).toBeVisible();
  await insideWindow(page, [...WORK, ...OVERSIGHT, ...ADMIN].map((id) => `app-nav-${id}`));
  expect((await page.getByTestId('app-main').boundingBox())!.y).toBe(bar.height);
  await noSidewaysScroll(page);
  // The user's menu, there, inside the window.
  await page.getByTestId('app-user-menu').click();
  await insideWindow(page, ['app-menu-theme-light', 'app-menu-theme-dark', 'app-menu-theme-system', 'app-menu-preferences']);
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('app-user-menu')).toBeFocused();
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  // Escape closes it, the focus on the button; from the keyboard it opens again.
  await page.keyboard.press('Escape');
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(button).toBeFocused();
  await expect(place(page, 'inbox')).toBeHidden();
  await page.keyboard.press('Enter');
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  // From the button, the mark after it in the head, the palette's Search
  // (nothing waits for the person), then the first place.
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe('app-nav-home');
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe('app-nav-search');
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe('app-nav-targets');
  await ringed(page);
  // A place: it goes there, and the navigation is closed again.
  await place(page, 'inbox').click();
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  await headingFocused(page);
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(place(page, 'inbox')).toBeHidden();
  await noSidewaysScroll(page);
  // The current place's link is no navigation: the navigation closes, and the focus is on the
  // button, not lost with the link that was hidden.
  await button.click();
  await place(page, 'inbox').click();
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(button).toBeFocused();
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  // A wider window: beside the page again, with nothing left open.
  await button.click();
  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(shell(page)).toHaveAttribute('data-layout', 'wide');
  await expect(shell(page)).toHaveAttribute('data-nav', 'full');
  await expect(shell(page)).not.toHaveAttribute('data-over');
  await expect(place(page, 'inbox')).toBeVisible();
});

test('a skip link goes to the main content, and a page with no user yet has the mark and no navigation @app', async ({ page, browser }) => {
  await page.goto(appUrl('recordings'));
  await expect(page.getByTestId('app-recordings')).toBeVisible();
  await headingFocused(page);
  // The first thing in the page's tab order, before the navigation; seen once it has the focus.
  const skip = page.getByTestId('app-skip');
  expect(await page.locator('a[href], button').first().getAttribute('data-testid')).toBe('app-skip');
  expect((await skip.boundingBox())!.width).toBeLessThanOrEqual(1);
  // Back from the first place: the palette's Search, the mark, the button.
  await place(page, 'targets').focus();
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Shift+Tab');
  await expect(skip).toBeFocused();
  await ringed(page);
  await expect(skip).toHaveText('Skip to main content');
  const box = (await skip.boundingBox())!;
  expect(box.width).toBeGreaterThan(100);
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.y).toBeGreaterThanOrEqual(0);
  // Enter: the view's heading, in `main`, with no navigation made.
  const before = await page.evaluate(() => history.length);
  await page.keyboard.press('Enter');
  await headingFocused(page);
  await expect(page).toHaveURL(appUrl('recordings'));
  expect(await page.evaluate(() => history.length)).toBe(before);
  await expect(page.getByTestId('app-main')).toHaveAttribute('id', 'app-main');
  await expect(skip).toHaveAttribute('href', '#app-main');

  // Signed out, on the login server: sign-in, an invitation's page, first run and any other page
  // have no navigation, no button and no skip link, at any width. Any other page has the mark (a
  // link home) in a bar across the top, the view under it; sign-in, an invitation's page and first
  // run have no bar: their welcome card, in the window's middle, has the mark and the name.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const out = await context.newPage();
  for (const [path, view] of [['sign-in', 'app-sign-in'], ['invite', 'app-invite'], ['setup', 'app-first-run'], ['nothing/here', 'app-not-found-view']] as const) {
    for (const viewport of [{ width: 1280, height: 800 }, { width: 375, height: 740 }]) {
      await out.setViewportSize(viewport);
      await out.goto(appUrl(path, loginUrl()));
      await expect(out.getByTestId(view)).toBeVisible();
      await expect(shell(out)).toHaveAttribute('data-layout', 'bare');
      await expect(out.getByRole('navigation')).toHaveCount(0);
      await expect(out.getByTestId('app-nav-toggle')).toHaveCount(0);
      await expect(out.getByTestId('app-skip')).toHaveCount(0);
      await expect(out.getByTestId('app-user-menu')).toHaveCount(0);
      if (view === 'app-not-found-view') {
        await expect(out.getByTestId('app-nav-home')).toBeVisible();
        await expect(out.getByTestId('app-nav-home').locator('svg')).toBeVisible();
        const bar = (await out.locator('header.shell-banner').boundingBox())!;
        expect(bar.width).toBe(viewport.width);
        expect((await out.getByTestId('app-main').boundingBox())!.y).toBe(bar.height);
      } else {
        await expect(out.locator('header.shell-banner')).toHaveCount(0);
        const brand = out.getByTestId(view).getByTestId('app-welcome-brand');
        await expect(brand).toHaveText('Salsa');
        await expect(brand.locator('svg')).toBeVisible();
        // The card in the middle: as much room on its left as on its right.
        const card = (await out.getByTestId(view).locator('.welcome-card').boundingBox())!;
        expect(Math.abs(card.x - (viewport.width - card.x - card.width))).toBeLessThanOrEqual(1);
      }
      await noSidewaysScroll(out);
    }
  }
  await context.close();

  // Signed in, the same pages never show without the navigation: sign-in goes on home, and an
  // invitation's page (an admin trying a link) has it, with the way on to Users.
  const frank = await appSignedIn(browser, 'frank@example.test');
  await frank.goto(appUrl('invite', loginUrl()));
  await expect(frank.getByTestId('app-invite')).toBeVisible();
  await expect(shell(frank)).toHaveAttribute('data-layout', 'wide');
  await expect(place(frank, 'users')).toBeVisible();
  await frank.goto(appUrl('sign-in', loginUrl()));
  await expect(frank.getByTestId('app-home')).toBeVisible();
  await expect(place(frank, 'targets')).toHaveAttribute('aria-current', 'page');
  await frank.context().close();
});

for (const theme of ['light', 'dark'] as const) {
  test(`axe finds nothing in the navigation collapsed, opened over the page and at a phone's width, in the ${theme} theme @app`, async ({ browser }) => {
    const page = await themed(browser, theme);
    // Collapsed, beside the page.
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.addInitScript(() => localStorage.setItem('salsa.nav', 'collapsed'));
    await confirmations(page, () => 3);
    await page.goto(appUrl());
    await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await expect(shell(page)).toHaveAttribute('data-nav', 'rail');
    await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText('3');
    expect(await axeViolations(page), 'collapsed').toEqual([]);
    // Its user menu open.
    await page.getByTestId('app-user-menu').click();
    expect(await axeViolations(page), 'collapsed, the menu open').toEqual([]);
    await page.keyboard.press('Escape');
    // A tablet's width, opened over the page.
    await page.setViewportSize({ width: 768, height: 1024 });
    await expect(shell(page)).toHaveAttribute('data-layout', 'narrow');
    expect(await axeViolations(page), 'narrow').toEqual([]);
    await toggle(page).click();
    await expect(shell(page)).toHaveAttribute('data-over', '');
    expect(await axeViolations(page), 'narrow, opened').toEqual([]);
    // A phone's width, closed and open.
    await page.setViewportSize({ width: 375, height: 740 });
    await expect(shell(page)).toHaveAttribute('data-layout', 'phone');
    expect(await axeViolations(page), 'phone').toEqual([]);
    await toggle(page).click();
    await expect(place(page, 'inbox')).toBeVisible();
    expect(await axeViolations(page), 'phone, opened').toEqual([]);
    await page.context().close();
  });
}
