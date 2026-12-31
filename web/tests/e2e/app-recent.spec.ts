// Home's Recent, as Guacamole's Recent Connections, on the login server. The
// targets a person opened last show above the list, newest first, from the server's audit log, so
// they follow the person to another browser and a new sign-in; Preferences turns them off (and
// back on), kept by the server. While Recent shows, the full list is headed "All targets", with its
// count. axe runs on home with the section shown, in both themes. Recent shows once a person has
// more targets than it holds (six): the test's users have two, so the pages that look at Recent are
// answered a first page of targets with six more on it (`PADS`), and one without them shows none.
//
// The e2e servers' users are shared across parallel workers and repeats: the test signs in as its
// own user for `test.info().repeatEachIndex` (ruth, seth or tara, each granted ops and lab: dev-ssh
// and lab-ssh), and puts the preference back on at its end.

import { type Browser, type Page, type Request, expect, test } from '@playwright/test';

import { appSignIn, appSignedIn, appUrl, auditEntries, axeViolations, meOf, openFromHome, openPreferences, panel, panelOpen } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

/** The test ids of `ids` in the order the page shows them: its flat tree, into shadow roots (home's
 * picker, <salsa-targets>) and through their slots to what the page put in them (Recent, the "All
 * targets" heading). */
function flatOrder(page: Page, ids: readonly string[]): Promise<string[]> {
  return page.evaluate((wanted) => {
    const out: string[] = [];
    const walk = (node: Node): void => {
      const id = node instanceof HTMLElement ? node.dataset['testid'] : undefined;
      if (id !== undefined && wanted.includes(id)) out.push(id);
      if (node instanceof HTMLSlotElement) {
        for (const n of node.assignedNodes({ flatten: true })) walk(n);
        return;
      }
      const root = node instanceof Element ? node.shadowRoot : null;
      for (const child of Array.from((root ?? node).childNodes)) walk(child);
    };
    walk(document.body);
    return out;
  }, ids);
}

const USERS = ['ruth', 'seth', 'tara'] as const;

/** This repeat's user. */
function userOf(): string {
  return `${USERS[test.info().repeatEachIndex % USERS.length]!}@example.test`;
}

/** The targets of `id`'s `session.opened` entries in the login server's audit, oldest first. */
function opened(id: string): string[] {
  return auditEntries(env('SALSA_E2E_LOGIN_STATE'))
    .filter((e) => e.action === 'session.opened' && e.actor === id)
    .map((e) => (e.detail as { target: string }).target);
}

/** The names home's Recent lists, in order. */
function recentOf(page: Page): Promise<string[]> {
  return page
    .getByTestId('app-recent-list')
    .locator('a[data-testid^="app-recent-target-"]')
    .evaluateAll((links) => links.map((a) => (a as HTMLElement).dataset['testid']!.slice('app-recent-target-'.length)));
}

/** Home's headings, in order, as `H2 Recent` (not a kept session's, also in the main region). */
function headingsOf(page: Page): Promise<string[]> {
  return page
    .getByTestId('app-home')
    .locator('h1, h2, h3')
    .evaluateAll((hs) => hs.map((h) => `${h.tagName} ${(h.textContent ?? '').trim()}`));
}

/** Waits for an answer to `path` (under /api/v1) that `act` asked for, read whole, and two frames to
 * render it. A request the page made before `act` isn't one: a reload cancels the first load's
 * read still on its way (home's agents read beside it, so it can be), and its
 * answer would never finish. One cancelled by `act` (a reload the page asked for in the meantime)
 * fails, and the wait goes on for one that finishes. */
async function answered(page: Page, path: string, act: () => Promise<void>): Promise<void> {
  const asked = new Set<Request>();
  const mine = (r: Request) => {
    if (new URL(r.url()).pathname === `/api/v1${path}`) asked.add(r);
  };
  page.on('request', mine);
  try {
    const finished = page.waitForEvent('requestfinished', (r) => asked.has(r));
    await act();
    await finished;
  } finally {
    page.off('request', mine);
  }
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
}

/** How many targets more the padded pages list: with the person's two, more than Recent holds. */
const PADS = 6;

/** A new context's page (axe's contexts bypass the CSP), signed in as `email`, once home's
 * preferences have been read; `asked` counts its requests for the recent targets, from the first.
 * With `padded`, the first page of every target (no search) has `PADS` more, after the server's own. */
async function signedInAtHome(browser: Browser, email: string, asked: { n: number }, padded = true): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
  const page = await context.newPage();
  if (padded)
    await page.route(
      (url) => url.pathname === '/api/v1/targets' && !url.searchParams.has('q') && !url.searchParams.has('cursor') && !url.searchParams.has('group'),
      async (route) => {
        // Asked from here, as the page asks: the server refuses a read that isn't same-origin.
        const answer = await route.fetch({ headers: { ...route.request().headers(), 'sec-fetch-site': 'same-origin' } });
        // Before the sign-in it answers no list: that goes as it is.
        if (!answer.ok()) return route.fulfill({ response: answer });
        const page = (await answer.json()) as { items: unknown[] };
        const pads = Array.from({ length: PADS }, (_, i) => ({ name: `zz-pad-${i}`, kind: 'ssh', host: 'pad.example.test' }));
        await route.fulfill({ response: answer, json: { ...page, items: [...page.items, ...pads] } });
      },
    );
  page.on('request', (r) => {
    if (new URL(r.url()).pathname === '/api/v1/me/recent-targets') asked.n += 1;
  });
  await answered(page, '/me/preferences', () => appSignIn(page, email));
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
  return page;
}

/** Sets Recent targets in Preferences, saves, and goes home. */
async function setRecent(page: Page, value: 'on' | 'off'): Promise<void> {
  await openPreferences(page);
  await page.getByTestId(`app-prefs-recent-${value}`).check();
  await page.getByTestId('app-prefs-save').click();
  await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');
  await page.getByTestId('app-nav-targets').click();
  await expect(page.getByTestId('salsa-targets-list')).toBeVisible();
}

test('home shows the targets the person opened last, newest first, in another browser; Preferences hides them @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const email = userOf();

  // A person who has opened nothing has no Recent: its answer is in, and nothing shows.
  const first = await appSignedIn(browser, email);
  await answered(first, '/me/recent-targets', () => first.reload().then(() => {}));
  await expect(first.getByTestId('salsa-targets-list')).toBeVisible();
  await expect(first.getByTestId('app-recent')).toHaveCount(0);
  await expect(first.getByTestId('app-all-title')).toHaveCount(0);
  const id = (await meOf(first)).id;
  expect(opened(id)).toEqual([]);

  // dev-ssh, then lab-ssh, each open and in the audit before the next.
  await first.goto(appUrl('targets/dev-ssh', loginUrl()));
  await panelOpen(panel(first, 'dev-ssh'));
  await expect.poll(() => opened(id)).toEqual(['dev-ssh']);
  await openFromHome(first, 'lab-ssh');
  await panelOpen(panel(first, 'lab-ssh'));
  await expect.poll(() => opened(id)).toEqual(['dev-ssh', 'lab-ssh']);
  await first.context().close();

  // Another browser, a new sign-in: both, newest first, above the list, each a link to its session.
  const asked = { n: 0 };
  const second = await signedInAtHome(browser, email, asked);
  await expect(second.getByTestId('app-recent')).toBeVisible();
  expect(await recentOf(second)).toEqual(['lab-ssh', 'dev-ssh']);
  await expect(second.getByRole('region', { name: 'Recent' })).toHaveAttribute('data-testid', 'app-recent');
  await expect(second.getByRole('heading', { level: 2, name: 'Recent' })).toBeVisible();
  const lab = second.getByTestId('app-recent-target-lab-ssh');
  await expect(lab).toHaveAttribute('href', '/app/targets/lab-ssh');
  await expect(lab).toContainText('SSH');
  // Recent comes after the search and before the list of every target, which still has both.
  const order = await flatOrder(second, ['salsa-targets-search', 'app-recent', 'salsa-targets-list']);
  expect(order).toEqual(['salsa-targets-search', 'app-recent', 'salsa-targets-list']);
  // The list of every target is headed apart from Recent, with its count beside it, so neither the
  // eye nor a screen reader's headings run Recent on into it. Nothing needs the person, so home has
  // no Needs you.
  await expect(second.getByRole('heading', { level: 2, name: 'All targets' })).toBeVisible();
  expect(await headingsOf(second)).toEqual(['H1 Targets', 'H2 What should an agent do?', 'H2 Recent', 'H2 All targets']);
  const between = await flatOrder(second, ['app-recent', 'app-all-title', 'salsa-targets-count', 'salsa-targets-list']);
  expect(between).toEqual(['app-recent', 'app-all-title', 'salsa-targets-count', 'salsa-targets-list']);
  await expect(second.getByTestId('app-recent').getByTestId('salsa-targets-count')).toHaveCount(0);
  await expect(second.getByTestId('salsa-targets-count')).toHaveText(`${2 + PADS} targets shown`);
  const box = async (testId: string) => (await second.getByTestId(testId).boundingBox())!;
  const [recentBox, allBox, listBox] = [await box('app-recent'), await box('app-all-title'), await box('salsa-targets-list')];
  expect(allBox.y).toBeGreaterThanOrEqual(recentBox.y + recentBox.height);
  expect(listBox.y).toBeGreaterThanOrEqual(allBox.y + allBox.height);
  await expect(second.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  await expect(second.getByTestId('salsa-target-lab-ssh')).toBeVisible();
  // By Tab: the search, then Recent's links, newest first, each with its Give a task,
  // then the list's.
  await second.getByTestId('salsa-targets-search').focus();
  for (const next of ['app-recent-target-lab-ssh', 'app-recent-task-lab-ssh', 'app-recent-target-dev-ssh', 'app-recent-task-dev-ssh', 'salsa-target-dev-ssh']) {
    await second.keyboard.press('Tab');
    await expect(second.getByTestId(next)).toBeFocused();
  }
  // A search hides Recent: home shows what matches, and Tab goes from the search to it. Cleared,
  // Recent is back.
  await second.getByTestId('salsa-targets-search').fill('lab');
  await expect(second.getByTestId('salsa-targets-count')).toHaveText('1 target shown');
  await expect(second.getByTestId('app-recent')).toHaveCount(0);
  await expect(second.getByTestId('app-all-title')).toHaveCount(0);
  await second.keyboard.press('Tab');
  await expect(second.getByTestId('salsa-target-lab-ssh')).toBeFocused();
  await second.getByTestId('salsa-targets-search').fill('');
  await expect(second.getByTestId('salsa-targets-count')).toHaveText(`${2 + PADS} targets shown`);
  expect(await recentOf(second)).toEqual(['lab-ssh', 'dev-ssh']);
  await expect(second.getByTestId('app-all-title')).toBeVisible();
  // axe finds nothing on home with Recent, in either theme.
  expect(await axeViolations(second)).toEqual([]);
  await second.getByTestId('app-user-menu').click();
  await second.getByTestId('app-menu-theme-dark').click();
  await expect(second.locator('html')).toHaveAttribute('data-theme', 'dark');
  // Read again in the kept theme, so axe sees its colours, not the switch's transition.
  await answered(second, '/me/recent-targets', () => second.reload().then(() => {}));
  await expect(second.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(second.getByTestId('app-recent')).toBeVisible();
  expect(await axeViolations(second)).toEqual([]);

  // Opening one from Recent makes it the newest.
  await second.getByTestId('app-recent-target-dev-ssh').click();
  await panelOpen(panel(second, 'dev-ssh'));
  await expect.poll(() => opened(id)).toEqual(['dev-ssh', 'lab-ssh', 'dev-ssh']);
  await answered(second, '/me/recent-targets', () => second.getByTestId('app-nav-targets').click());
  expect(await recentOf(second)).toEqual(['dev-ssh', 'lab-ssh']);

  // Turned off in Preferences: the section is gone, and home doesn't ask for it.
  asked.n = 0;
  await setRecent(second, 'off');
  await expect(second.getByTestId('app-recent')).toHaveCount(0);
  await expect(second.getByTestId('app-all-title')).toHaveCount(0);
  // Home's agents above: Working lists the session open on dev-ssh.
  expect(await headingsOf(second)).toEqual(['H1 Targets', 'H2 What should an agent do?', 'H3 Working']);
  expect(asked.n).toBe(0);
  await second.context().close();

  // Kept by the server: a new sign-in in another browser has no Recent either, and never asks.
  const third = await signedInAtHome(browser, email, asked);
  await expect(third.getByTestId('app-recent')).toHaveCount(0);
  expect(asked.n).toBe(0);
  // On again (the default, as the test found it): Recent is back.
  await setRecent(third, 'on');
  await expect(third.getByTestId('app-recent')).toBeVisible();
  expect(await recentOf(third)).toEqual(['dev-ssh', 'lab-ssh']);
  await third.context().close();

  // With the person's two targets alone, no more than Recent holds, home has no Recent, though it
  // is on and they opened both: the list under it would say the same twice.
  const few = await signedInAtHome(browser, email, asked, false);
  await answered(few, '/me/recent-targets', () => few.reload().then(() => {}));
  await expect(few.getByTestId('salsa-targets-count')).toHaveText('2 targets shown');
  await expect(few.getByTestId('app-recent')).toHaveCount(0);
  await expect(few.getByTestId('app-all-title')).toHaveCount(0);
  await few.context().close();
});
