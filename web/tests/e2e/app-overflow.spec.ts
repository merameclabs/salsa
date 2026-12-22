// No route of the app scrolls sideways or overflows at a desktop's width (1280) or a tablet's (768):
// every view of `routes.ts`'s `VIEWS`, as it opens by
// default, measured by app-overflow-helpers.ts, which the harness's `browser overflow` runs too.
// The test fails for a view it measured at no width, so a new route can't arrive unmeasured.
//
// A change to the app runs this file before it lands (`checks/app/gate.sh`, `app.overflow`), not
// only a change to it: a layout's change breaks a page that its own spec files don't look at.
//
// Who sees each view (`Visit.who`): an admin on the `--dev` server; frank, the login server's admin,
// for a person's own pages and the people's; signed out, on the login server, for sign-in's. Each
// width is a page loaded at that width, so a terminal has fitted itself to its box.
//
// Its browser draws scrollbars that take room, as a person's Chromium does on Linux and Windows,
// and as the harness's does: Playwright's headless default (`--hide-scrollbars`) would hide what a
// list's scrollbar does to the page (the measure's `scrollbar`). The suite's other specs keep it.

import { type Page, expect, test as base } from '@playwright/test';

import { VIEWS } from '../../app/src/routes.ts';
import { choose, fill } from './app-admin-helpers.ts';
import { appSignedIn, appUrl } from './app-helpers.ts';
import { type Measure, type Who, counts, describe, laidOut, measure, routeVisits, settled, viewAt } from './app-overflow-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

const test = base.extend({
  launchOptions: [
    async ({ launchOptions }, use) => {
      await use({ ...launchOptions, ignoreDefaultArgs: ['--hide-scrollbars'] });
    },
    { scope: 'worker' },
  ],
});

const WIDTHS = [1280, 768];
const TARGET = 'dev-ssh';

/** Loads `path` (under the server `base`) at `width`, waits for one of `ready`'s test ids with
 * nothing loading, and measures it. */
async function measured(page: Page, base: string, path: string, ready: string, width: number): Promise<Measure> {
  await page.setViewportSize({ width, height: 800 });
  await page.goto(new URL(path, base).href);
  await expect.poll(() => page.evaluate(settled, ready.split('|')), { message: `${path} at ${width} shows ${ready}`, timeout: 15_000 }).toBe('shown');
  await page.evaluate(laidOut);
  return page.evaluate(measure);
}

/** Measures each view `who` sees on `page`, at each width: what counts, as lines, and the views
 * measured. */
async function overflows(page: Page, base: string, who: Who, user: string, session: string | null): Promise<{ found: string[]; views: Set<string> }> {
  const found: string[] = [];
  const views = new Set<string>();
  for (const { view, visit } of routeVisits({ target: TARGET, user, session })) {
    if (visit.who !== who) continue;
    for (const width of WIDTHS) {
      const m = await measured(page, base, visit.path, visit.ready, width);
      expect(viewAt(page.url()), `${visit.path}: the page's route`).toBe(view);
      for (const [k, line] of describe(m).entries()) {
        const f = m.found[k];
        if (f !== undefined && counts(f, width)) found.push(`${view} at ${width}: ${line}`);
      }
    }
    views.add(view);
  }
  return { found, views };
}

/** The views `who` sees. */
function viewsOf(who: Who): string[] {
  return routeVisits({ target: TARGET, user: '', session: null })
    .filter((r) => r.visit.who === who)
    .map((r) => r.view);
}

test('no route scrolls sideways or overflows at 1280 or 768, as an admin @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: 'reduce' });
  // A session to join, opened at the widest width and kept open (Samples says why).
  const owner = await context.newPage();
  await measured(owner, salsaUrl(), appUrl(`targets/${TARGET}`), 'app-session-terminal', Math.max(...WIDTHS));
  const session = await owner.getByTestId('app-session-terminal').evaluate((e) => (e as unknown as { status: { session: string | null } }).status.session);
  expect(session).not.toBeNull();
  const { found, views } = await overflows(await context.newPage(), salsaUrl(), 'admin', 'dev', session);
  await context.close();
  expect(found).toEqual([]);
  expect([...views].sort()).toEqual(viewsOf('admin').sort());
});

test("no person's or people's page scrolls sideways or overflows at 1280 or 768 @app", async ({ browser }) => {
  test.setTimeout(60_000);
  const page = await appSignedIn(browser, 'frank@example.test', '', { reducedMotion: 'reduce' });
  const me = await page.evaluate(async () => ((await (await fetch('/api/v1/me')).json()) as { id: string }).id);
  const { found, views } = await overflows(page, loginUrl(), 'login', me, null);
  await page.context().close();
  expect(found).toEqual([]);
  expect([...views].sort()).toEqual(viewsOf('login').sort());
});

test('no signed-out page scrolls sideways or overflows at 1280 or 768 @app', async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: 'reduce' });
  const { found, views } = await overflows(await context.newPage(), loginUrl(), 'signed-out', '', null);
  await context.close();
  expect(found).toEqual([]);
  expect([...views].sort()).toEqual(viewsOf('signed-out').sort());
});

test('every view of the router has a visit, and is one of the three above @app', () => {
  const who = new Set<Who>(['admin', 'login', 'signed-out']);
  const all = routeVisits({ target: TARGET, user: '', session: null });
  expect(all.map((r) => r.view)).toEqual([...VIEWS]);
  expect(all.filter((r) => !who.has(r.visit.who)).map((r) => r.view)).toEqual([]);
});

// A pin's width was its letters': the dev server's host key pin, new
// each run, fitted its field or was cut off by a few pixels by the luck of its characters. Each
// pin here is the widest one of its kind, which a proportional font cut off every time.
test('a pin of the widest characters shows whole in its field, at 1280 and 768 @app', async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: 'reduce' });
  const page = await context.newPage();
  const cut = async () => describe(await page.evaluate(laidOut).then(() => page.evaluate(measure))).filter((l) => l.startsWith('✗'));
  for (const width of WIDTHS) {
    await measured(page, salsaUrl(), appUrl('admin/targets/new'), 'app-admin-save', width);
    await fill(page, 'host_trust.sha256', `SHA256:${'W'.repeat(43)}`);
    expect(await cut(), `ssh at ${width}`).toEqual([]);
    await choose(page, 'kind', 'rdp');
    await fill(page, 'cert_sha256', '0'.repeat(64));
    expect(await cut(), `rdp at ${width}`).toEqual([]);
  }
  await context.close();
});

// A config target's form is disabled, and a disabled <input> neither scrolls nor wraps: its pin
// was cut off where the view was narrower than the pin.
// It is the pin's text, which wraps: whole at a phone's width too, where it is longer than a line.
test("a config target's pin shows whole as its text, at 1280, 768 and 360 @app", async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: 'reduce' });
  const page = await context.newPage();
  const id = 'admin-field-host_trust.sha256';
  for (const width of [...WIDTHS, 360]) {
    const m = await measured(page, salsaUrl(), appUrl(`admin/targets/${TARGET}`), 'app-admin-read-only', width);
    expect(describe(m).filter((l) => l.startsWith('✗') && l.includes(id)), `at ${width}`).toEqual([]);
    const pin = await page.evaluate(
      async (name) => ((await (await fetch(`/api/v1/admin/targets/${name}`)).json()) as { settings: { host_trust: { sha256: string } } }).settings.host_trust.sha256,
      TARGET,
    );
    expect(pin).toMatch(/^SHA256:[A-Za-z0-9+/]{43}$/);
    const shown = page.getByTestId(id);
    await expect(shown).toHaveText(pin);
    const box = await shown.evaluate((e) => {
      const r = e.getBoundingClientRect();
      return { right: r.right, window: document.documentElement.clientWidth, scroll: e.scrollWidth, client: e.clientWidth, lines: Math.round(r.height / parseFloat(getComputedStyle(e).lineHeight)) };
    });
    expect(box.right, `at ${width}: inside the window`).toBeLessThanOrEqual(box.window);
    expect(box.scroll, `at ${width}: nothing hidden`).toBeLessThanOrEqual(box.client);
    // One line where the view has the room; more at a phone's width, none of it cut off.
    expect(box.lines > 1, `at ${width}: ${box.lines} line(s)`).toBe(width === 360);
  }
  await context.close();
});

test('a table made 2000 px wide is named by its test id, in its region and past the window @app', async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: 'reduce' });
  const page = await context.newPage();
  const at1280 = await measured(page, salsaUrl(), appUrl('admin/targets'), 'app-admin-table', 1280);
  expect(at1280.found.filter((f) => counts(f, 1280))).toEqual([]);
  // Wider than its region, which scrolls: an overflow at 1280, the table named as what is widest.
  await page.getByTestId('app-admin-table').evaluate((t) => {
    (t as HTMLElement).style.width = '2000px';
  });
  const inRegion = await page.evaluate(measure);
  expect(inRegion.found.filter((f) => counts(f, 1280))).toEqual([
    expect.objectContaining({ kind: 'scrolls', what: 'app-admin-table-region', widest: 'app-admin-table, 2000 px wide' }),
  ]);
  // A region that doesn't scroll: the page does, past the window by the table, named; at 768 too.
  await page.getByTestId('app-admin-table-region').evaluate((r) => {
    (r as HTMLElement).style.overflowX = 'visible';
  });
  for (const width of [1280, 768]) {
    await page.setViewportSize({ width, height: 800 });
    await page.evaluate(laidOut);
    const kinds = (await page.evaluate(measure)).found.filter((f) => counts(f, width)).map((f) => `${f.kind} ${f.what}`);
    expect(kinds, `at ${width}`).toEqual(expect.arrayContaining(['page the page', 'past app-admin-table']));
  }
  await context.close();
});

test("a tab list whose scrollbar takes the bar's height is named by its test id, and the screen isn't resized by the measure @app", async ({ browser }) => {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: 'reduce' });
  const page = await context.newPage();
  // The scrollbars are drawn: a box that scrolls sideways loses height to one.
  expect(
    await page.evaluate(() => {
      const box = document.createElement('div');
      box.style.cssText = 'overflow-x: scroll; width: 50px; height: 50px';
      document.body.append(box);
      return box.offsetHeight - box.clientHeight;
    }),
  ).toBeGreaterThan(0);
  const before = await measured(page, salsaUrl(), appUrl(`targets/${TARGET}`), 'app-session-terminal', 1280);
  expect(before.found.filter((f) => counts(f, 1280))).toEqual([]);
  // The bar's tab list as it was before a fix: a thin scrollbar that takes room
  // when the tabs scroll, which made the bar 1 px taller and the screen 1 px shorter. One tab is
  // enough: the measure shows the scrollbar whether the list scrolls now or not.
  const tabs = page.getByTestId('app-tabs');
  await tabs.evaluate((t) => (t as HTMLElement).style.setProperty('scrollbar-width', 'thin'));
  await page.evaluate(laidOut);
  const screen = () => page.getByTestId(`app-panel-${TARGET}`).evaluate((e) => e.getBoundingClientRect().toJSON() as unknown);
  const box = await screen();
  const thin = await page.evaluate(measure);
  expect(thin.found.filter((f) => counts(f, 1280))).toEqual([
    expect.objectContaining({ kind: 'scrollbar', what: 'app-tabs', by: 1, resizes: `app-panel-${TARGET}` }),
  ]);
  expect(describe(thin)).toContain(`✗ scrollbar app-tabs by 1 px (it resizes app-panel-${TARGET})`);
  // The page is as it was: the list's own style, the screen's box.
  expect(await tabs.evaluate((t) => [(t as HTMLElement).style.overflowX, (t as HTMLElement).style.overflowY])).toEqual(['', '']);
  await page.evaluate(laidOut);
  expect(await screen()).toEqual(box);
  // A scrollbar that takes no room, as the bar has now, changes nothing.
  await tabs.evaluate((t) => (t as HTMLElement).style.setProperty('scrollbar-width', 'none'));
  expect((await page.evaluate(measure)).found.filter((f) => counts(f, 1280))).toEqual([]);
  await context.close();
});
