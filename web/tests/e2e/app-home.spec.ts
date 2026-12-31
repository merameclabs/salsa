// Home on the login server. Each user sees the targets their roles give
// them (alice ops: dev-ssh; dave ops and lab: dev-ssh and lab-ssh; carol none), the search is the
// URL's `q`, and a live region says how many show.

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, axeViolations } from './app-helpers.ts';
import { loginUrl } from './helpers.ts';

/** The names home lists, in order. */
async function listed(page: Page): Promise<string[]> {
  return page.getByTestId('salsa-targets-list').locator('a[data-testid^="salsa-target-"]').evaluateAll((links) =>
    links.map((a) => (a as HTMLElement).dataset['testid']!.slice('salsa-target-'.length)),
  );
}

test("home lists the user's targets by role, and the search filters them @app", async ({ browser }) => {
  // alice (ops): dev-ssh alone, a link to its session with its kind.
  const alice = await appSignedIn(browser, 'alice@example.test');
  await expect(alice.getByTestId('salsa-targets-list')).toBeVisible();
  expect(await listed(alice)).toEqual(['dev-ssh']);
  // No folder holds a target of alice's: once her folders are read, home shows
  // none of them, no breadcrumb either, as before folders.
  const folders = await alice.request.get(`${loginUrl()}/api/v1/target-groups`, { headers: { 'sec-fetch-site': 'same-origin' } });
  expect(folders.status(), await folders.text()).toBe(200);
  expect((await folders.json()).items).toEqual([]);
  await expect.poll(() => alice.evaluate(() => performance.getEntriesByType('resource').some((e) => new URL(e.name).pathname === '/api/v1/target-groups'))).toBe(true);
  await expect(alice.getByTestId('app-folders')).toHaveCount(0);
  const link = alice.getByTestId('salsa-target-dev-ssh');
  await expect(link).toHaveAttribute('href', '/app/targets/dev-ssh');
  await expect(link).toContainText('dev-ssh');
  await expect(link).toContainText('SSH');
  const count = alice.getByTestId('salsa-targets-count');
  await expect(count).toHaveAttribute('role', 'status');
  await expect(count).toHaveText('1 target shown');
  await expect(alice.getByTestId('salsa-targets-more')).toHaveCount(0);
  // Another role's target isn't there, by search nor by its deep link.
  await alice.getByTestId('salsa-targets-search').fill('lab');
  await expect(alice.getByTestId('salsa-targets-none-match')).toHaveText('No target matches “lab”.');
  await expect(count).toHaveText('0 targets shown');
  await expect(alice).toHaveURL(appUrl('?q=lab', loginUrl()));
  await alice.goto(appUrl('targets/lab-ssh', loginUrl()));
  await expect(alice.getByTestId('app-not-found')).toContainText('No target lab-ssh, or you may not use it.');
  await alice.context().close();

  // dave (ops and lab): two, and the search filters them, in the URL.
  const dave = await appSignedIn(browser, 'dave@example.test');
  await expect(dave.getByTestId('salsa-targets-list')).toBeVisible();
  expect(await listed(dave)).toEqual(['dev-ssh', 'lab-ssh']);
  await expect(dave.getByTestId('salsa-targets-count')).toHaveText('2 targets shown');
  const search = dave.getByTestId('salsa-targets-search');
  await expect(search).toHaveAttribute('type', 'search');
  await expect(dave.getByLabel('Search targets')).toHaveAttribute('data-testid', 'salsa-targets-search');
  await search.pressSequentially('LAB');
  await expect(dave).toHaveURL(appUrl('?q=LAB', loginUrl()));
  await expect.poll(() => listed(dave)).toEqual(['lab-ssh']);
  await expect(dave.getByTestId('salsa-targets-count')).toHaveText('1 target shown');
  // The URL's q, from a deep link; and a search that matches nothing.
  await dave.goto(appUrl('?q=dev', loginUrl()));
  await expect(dave.getByTestId('salsa-targets-search')).toHaveValue('dev');
  await expect.poll(() => listed(dave)).toEqual(['dev-ssh']);
  await dave.getByTestId('salsa-targets-search').fill('nothing-like-it');
  await expect(dave.getByTestId('salsa-targets-none-match')).toBeVisible();
  await expect(dave.getByTestId('salsa-targets-list')).toHaveCount(0);
  await expect(dave.getByTestId('salsa-targets-empty')).toHaveCount(0);
  // Cleared: both again, and no q.
  await dave.getByTestId('salsa-targets-search').fill('');
  await expect.poll(() => listed(dave)).toEqual(['dev-ssh', 'lab-ssh']);
  await expect(dave).toHaveURL(appUrl('', loginUrl()));
  // Each change asks again, and an older answer that comes later is dropped: the first search's
  // answer is held until after the second's.
  let release: () => void = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await dave.route(
    (url) => url.pathname === '/api/v1/targets' && url.searchParams.get('q') === 'dev',
    async (route) => {
      await held;
      await route.continue();
    },
  );
  await dave.getByTestId('salsa-targets-search').fill('dev');
  await dave.getByTestId('salsa-targets-search').fill('lab');
  await expect.poll(() => listed(dave)).toEqual(['lab-ssh']);
  const late = dave.waitForResponse((r) => {
    const url = new URL(r.url());
    return url.pathname === '/api/v1/targets' && url.searchParams.get('q') === 'dev';
  });
  release();
  // The held answer arrives, whole, and the app has had two frames to render it.
  await (await late).finished();
  await dave.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  expect(await listed(dave)).toEqual(['lab-ssh']);
  await dave.context().close();

  // carol (no role): the empty state, not none-match.
  const carol = await appSignedIn(browser, 'carol@example.test');
  await expect(carol.getByTestId('salsa-targets-empty')).toHaveText('You have no targets yet. Ask an admin to give you access.');
  await expect(carol.getByTestId('salsa-targets-list')).toHaveCount(0);
  await expect(carol.getByTestId('salsa-targets-none-match')).toHaveCount(0);
  await expect(carol.getByTestId('salsa-targets-count')).toHaveText('0 targets shown');
  await carol.context().close();
});

test("home's tiles show each target's host in muted text, and a long one wraps @app", async ({ browser }) => {
  // alice's list and Recent, each with dev-ssh at a host of 200 characters and no space (the answers
  // the server would give, with that host), at 1280 and 768, in both themes.
  const host = `h${'0123456789'.repeat(20)}.example.test`;
  const page = await appSignedIn(browser, 'alice@example.test', '', { bypassCSP: true });
  await page.route(
    (url) => url.pathname === '/api/v1/targets' && !url.searchParams.has('q'),
    // With six more, so that Recent shows: more targets than it holds.
    (route) => route.fulfill({ json: { items: [{ name: 'dev-ssh', kind: 'ssh', host }, ...Array.from({ length: 6 }, (_, i) => ({ name: `pad-${i}`, kind: 'ssh', host: null }))], next_cursor: null } }),
  );
  await page.route(
    (url) => url.pathname === '/api/v1/me/recent-targets',
    (route) => route.fulfill({ json: { items: [{ name: 'dev-ssh', kind: 'ssh', host, opened_at: '2026-12-01T00:00:00Z' }] } }),
  );
  for (const [width, theme] of [[1280, 'light'], [768, 'dark']] as const) {
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    await page.reload();
    const tile = page.getByTestId('salsa-target-dev-ssh');
    const recent = page.getByTestId('app-recent-target-dev-ssh');
    await expect(tile).toContainText(host);
    await expect(recent).toContainText(host);
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const link of [tile, recent]) {
      // The host is in muted text, as the kind is: not the name's colour.
      const colours = await link.evaluate((a, h) => {
        const spans = Array.from(a.querySelectorAll('span')).filter((s) => s.children.length === 0);
        const of = (text: string) => getComputedStyle(spans.find((s) => s.textContent === text)!).color;
        return { name: of('dev-ssh'), kind: of('SSH'), host: of(h) };
      }, host);
      expect(colours.host, `${width} ${theme}`).toBe(colours.kind);
      expect(colours.host, `${width} ${theme}`).not.toBe(colours.name);
      // It wraps inside its tile, which scrolls nothing sideways.
      const fit = await link.evaluate((a) => ({ scroll: a.scrollWidth, client: a.clientWidth, height: a.getBoundingClientRect().height }));
      expect(fit.scroll, `${width} ${theme}`).toBeLessThanOrEqual(fit.client);
      expect(fit.height, `${width} ${theme}: on several lines`).toBeGreaterThan(80);
    }
    const page_ = await page.evaluate(() => ({ scroll: document.documentElement.scrollWidth, client: document.documentElement.clientWidth }));
    expect(page_.scroll, `${width} ${theme}: the page scrolls sideways`).toBeLessThanOrEqual(page_.client);
    expect(await axeViolations(page), `${width} ${theme}`).toEqual([]);
  }
  await page.context().close();
});
