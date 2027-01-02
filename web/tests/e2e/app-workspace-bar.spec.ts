// A session's screen under one slim bar. The bar is the tabs (each with
// its kind's icon, its state's dot and a close button) and the session's actions (Agent, Full
// screen, the Session menu, which holds Details, Close and the escape chord's hint); the screen
// takes the rest of the window. Its state shows over it: a skeleton with the target's name while
// it connects, a line over the screen while it reconnects, and what ended it with Reopen.

import { type Locator, type Page, type Route, chromium, expect, test } from '@playwright/test';

import {
  type Theme,
  appUrl,
  axeViolations,
  dropConnection,
  focused,
  panel,
  panelElement,
  panelOpen,
  ringed,
  themed,
} from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

test.use({ viewport: { width: 1280, height: 800 } });

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** The element's box, the box of the screen and the agent panel beside it, the navigation's
 * edge and the window's size. */
async function boxes(p: Locator): Promise<{ top: number; bottom: number; left: number; right: number; mainLeft: number; mainRight: number; nav: number; width: number; height: number }> {
  return panelElement(p).evaluate((e) => {
    const r = e.getBoundingClientRect();
    const main = e.closest('.session-main')!.getBoundingClientRect();
    const nav = document.querySelector('header.shell-banner')!.getBoundingClientRect();
    return { top: r.top, bottom: r.bottom, left: r.left, right: r.right, mainLeft: main.left, mainRight: main.right, nav: nav.right, width: innerWidth, height: innerHeight };
  });
}

/** At 1280 × 800 the screen starts at most 120 px down, and fills the rest: to the window's foot,
 * and from the navigation's edge to the window's far side (with the agent panel when it shows). */
async function fills(p: Locator): Promise<void> {
  const b = await boxes(p);
  const said = JSON.stringify(b);
  expect(b.top, said).toBeLessThanOrEqual(120);
  expect(b.bottom, said).toBeGreaterThanOrEqual(b.height - 24);
  expect(b.mainLeft - b.nav, said).toBeLessThanOrEqual(24);
  expect(b.mainRight, said).toBeGreaterThanOrEqual(b.width - 24);
  expect(b.left - b.mainLeft, said).toBeLessThanOrEqual(1);
}

test("a terminal's screen and a desktop's start at most 120 px down at 1280 × 800, and fill the rest @app", async ({ page }) => {
  await page.goto(appUrl('targets/dev-ssh'));
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  await fills(ssh);
  // The bar is one line, above the screen: the tab, the actions.
  const top = (await boxes(ssh)).top;
  for (const id of ['app-tab-dev-ssh', 'app-tab-close-dev-ssh', 'app-session-agent', 'app-session-fullscreen', 'app-session-menu']) {
    const box = (await page.getByTestId(id).boundingBox())!;
    expect(box.y + box.height, id).toBeLessThanOrEqual(top);
    expect(box.y, id).toBeLessThan(60);
  }
  // The session's name is said once, by its tab, which starts the bar: the heading is there for a
  // screen reader (its name, in the page's outline), and takes no room and no click.
  const heading = page.getByTestId('app-session-target');
  await expect(heading).toHaveText('dev-ssh');
  await expect(page.getByRole('heading', { level: 1, name: 'dev-ssh' })).toHaveCount(1);
  const bar = (await page.getByTestId('app-tabs').boundingBox())!;
  const first = (await page.getByTestId('app-tab-dev-ssh').boundingBox())!;
  expect(first.x - bar.x).toBeLessThanOrEqual(1);
  expect(bar.x - (await boxes(ssh)).mainLeft).toBeLessThanOrEqual(1);
  expect(await heading.evaluate((e) => {
    const r = e.getBoundingClientRect();
    return document.elementsFromPoint(r.left + r.width / 2, r.top + r.height / 2).includes(e);
  })).toBe(false);

  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl(`targets/${desktop.target}`));
  const d = panel(page, desktop.target);
  await panelOpen(d);
  await expect(d.getByTestId('app-session-desktop')).toBeVisible();
  await fills(d);
});

test('every action is in the bar or the Session menu, by mouse and by keyboard @app', async ({ page }) => {
  await page.goto(appUrl('targets/dev-ssh'));
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  const tab = page.getByTestId('app-tab-dev-ssh');
  await expect(tab).toHaveAttribute('data-status', 'open');
  await expect(tab).toHaveAccessibleName('dev-ssh');
  await expect(tab).toHaveAttribute('aria-keyshortcuts', 'Delete');
  // The actions, in their order, named; Full screen's tooltip is the escape chord's hint, which is
  // also the Session menu's foot (and no line of its own).
  await expect(ssh.getByTestId('app-session-files')).toBeVisible();
  const names = await ssh.getByTestId('app-session-toolbar').locator('button').evaluateAll((list) =>
    list.map((b) => `${(b as HTMLElement).dataset['testid']}`),
  );
  expect(names).toEqual(['app-session-agent', 'app-session-files', 'app-session-fullscreen', 'app-session-menu']);
  await expect(ssh.getByTestId('app-session-agent')).toHaveAccessibleName('Agent');
  await expect(ssh.getByTestId('app-session-files')).toHaveAccessibleName('Files');
  await expect(ssh.getByTestId('app-session-fullscreen')).toHaveAccessibleName('Full screen');
  await expect(ssh.getByTestId('app-session-menu')).toHaveAccessibleName('Session menu');
  const hint = 'Ctrl+Alt+Shift+Enter leaves the session';
  await expect(ssh.getByTestId('app-session-fullscreen')).toHaveAttribute('title', hint);
  await expect(ssh.getByTestId('app-session-hint')).toBeHidden();
  // The first session says it once, as a toast at the screen's top end (not the window's foot,
  // where it would take a click meant for the screen's corner), which goes by itself.
  const tip = ssh.getByTestId('app-session-tip');
  await expect(tip).toContainText(hint);
  const tipBox = (await tip.boundingBox())!;
  const screenBox = (await panelElement(ssh).boundingBox())!;
  expect(tipBox.y).toBeLessThan(screenBox.y + 60);
  await expect(tip).toHaveCount(0, { timeout: 10_000 });
  // Not again: a reload, the same browser.
  await page.reload();
  await panelOpen(ssh);
  await expect(ssh.getByTestId('app-session-skeleton')).toHaveCount(0);
  await expect(tip).toHaveCount(0);

  // By mouse: Agent shows and hides its panel; Full screen; the menu's Details, and its own Hide.
  const agent = ssh.getByTestId('app-session-agent');
  await agent.click();
  await expect(agent).toHaveAttribute('aria-expanded', 'true');
  await expect(ssh.getByTestId('app-agent-panel')).toBeVisible();
  await fills(ssh);
  await agent.click();
  await expect(agent).toHaveAttribute('aria-expanded', 'false');
  await ssh.getByTestId('app-session-fullscreen').click();
  await expect.poll(() => page.evaluate(() => (document.fullscreenElement as HTMLElement | null)?.dataset['testid'] ?? null)).toBe('app-session-terminal');
  await page.evaluate(() => document.exitFullscreen());
  await expect.poll(() => page.evaluate(() => document.fullscreenElement)).toBeNull();
  const menu = ssh.getByTestId('app-session-menu');
  await menu.click();
  await expect(ssh.getByTestId('app-session-hint')).toBeVisible();
  await expect(ssh.getByTestId('app-session-hint')).toHaveText(hint);
  await ssh.getByTestId('app-session-details').click();
  await expect(ssh.getByTestId('app-session-details-panel')).toBeVisible();
  await ssh.getByTestId('app-session-details-hide').click();
  await expect(ssh.getByTestId('app-session-details-panel')).toBeHidden();
  await expect(menu).toBeFocused();

  // By keyboard: the escape chord to Full screen; Shift+Tab past Files to Agent, whose panel takes the focus.
  await panelElement(ssh).click();
  await page.keyboard.press('Control+Alt+Shift+Enter');
  await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();
  await ringed(page);
  await page.keyboard.press('Shift+Tab');
  await expect(ssh.getByTestId('app-session-files')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(agent).toBeFocused();
  await ringed(page);
  await page.keyboard.press('Enter');
  await expect(agent).toHaveAttribute('aria-expanded', 'true');
  await expect.poll(() => page.evaluate(() => document.querySelector('[data-testid="app-agent-panel"]')!.contains(document.activeElement))).toBe(true);
  await agent.focus();
  await page.keyboard.press('Enter');
  await expect(agent).toHaveAttribute('aria-expanded', 'false');
  // Full screen by Enter.
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => (document.fullscreenElement as HTMLElement | null)?.dataset['testid'] ?? null)).toBe('app-session-terminal');
  await page.evaluate(() => document.exitFullscreen());
  await expect.poll(() => page.evaluate(() => document.fullscreenElement)).toBeNull();
  // The menu: Details by its keys, which toggles it.
  await menu.focus();
  await page.keyboard.press('ArrowUp');
  await expect(ssh.getByTestId('app-session-close')).toBeFocused();
  // It is in groups, a line between them: what goes to the computer (dev-ssh's files), how the
  // screen shows, showing it to others, and what any session has.
  const groups = await ssh.getByTestId('app-session-menu-list').evaluate((list) =>
    [...list.querySelectorAll('[role="separator"], [role^="menuitem"]')].map((e) => (e.getAttribute('role') === 'separator' ? '-' : (e as HTMLElement).dataset['testid'])),
  );
  expect(groups).toEqual([
    'app-session-menu-upload',
    'app-session-menu-download',
    '-',
    'app-session-menu-screen-reader',
    '-',
    'app-session-menu-copy-link',
    'app-session-menu-share',
    '-',
    'app-session-details',
    'app-session-close',
  ]);
  await page.keyboard.press('ArrowUp');
  await expect(ssh.getByTestId('app-session-details')).toBeFocused();
  await ringed(page);
  await page.keyboard.press('Enter');
  await expect(ssh.getByTestId('app-session-details-panel')).toBeVisible();
  await expect(menu).toBeFocused();
  await page.keyboard.press('Enter');
  await page.keyboard.press('End');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press(' ');
  await expect(ssh.getByTestId('app-session-details-panel')).toBeHidden();

  // A second tab, a join of the same session: its close button closes it, by mouse.
  const id = (await panelElement(ssh).evaluate((e) => (e as unknown as { status: { session: string } }).status.session))!;
  await page.evaluate((u) => {
    history.pushState(null, '', u);
    dispatchEvent(new PopStateEvent('popstate'));
  }, `/app/sessions/${id}?kind=terminal`);
  const joined = panel(page, `join.${id}`);
  await panelOpen(joined);
  await expect(page.getByTestId(`app-tab-join.${id}`)).toHaveAttribute('aria-selected', 'true');
  await page.getByTestId(`app-tab-close-join.${id}`).click();
  await expect(page.getByTestId(`app-tab-join.${id}`)).toHaveCount(0);
  await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('aria-selected', 'true');
  await expect(ssh).toBeVisible();
  // And Delete on the tab closes the last, by keyboard: home, in the search.
  await page.getByTestId('app-tab-dev-ssh').focus();
  await page.keyboard.press('Delete');
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
});

/** Whether the tab is whole in the tab list's view, and its name isn't cut short. */
async function whole(page: Page, testId: string): Promise<{ inView: boolean; cut: boolean; width: number }> {
  return page.getByTestId(testId).evaluate((e) => {
    const tab = e.parentElement!.getBoundingClientRect();
    const list = e.closest('[role="tablist"]')!.getBoundingClientRect();
    // The name is what a tab cuts short (its word for a tab that waits stays whole), in its text's room.
    const cut = ['.ds-tab-text', '.ds-tab-label'].some((part) => {
      const el = e.querySelector(part) as HTMLElement;
      return el.scrollWidth > el.clientWidth;
    });
    return { inView: tab.left >= list.left - 1 && tab.right <= list.right + 1, cut, width: tab.width };
  });
}

/** Navigates in place, as a link does (the workspace keeps its tabs). */
async function goInPlace(page: Page, url: string): Promise<void> {
  await page.evaluate((u) => {
    history.pushState(null, '', u);
    dispatchEvent(new PopStateEvent('popstate'));
  }, url);
}

test("eight tabs keep their names and scroll, the selected one in view; closing another tab keeps the focus @app", async ({ page }) => {
  await page.goto(appUrl('targets/dev-ssh'));
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  // Seven more tabs, the workspace's limit: joins of sessions that don't exist fail, and keep their tabs.
  for (let k = 0; k < 7; k += 1) await goInPlace(page, `/app/sessions/none-${k}?kind=terminal`);
  const tabs = page.getByTestId('app-tabs').getByRole('tab');
  await expect(tabs).toHaveCount(8);
  await page.getByTestId('app-tab-dev-ssh').click();
  await expect(ssh).toBeVisible();
  await ssh.getByTestId('app-session-agent').click();
  await expect(ssh.getByTestId('app-agent-panel')).toBeVisible();

  // No name is cut short: the list scrolls sideways instead, and the page doesn't.
  const ids = ['app-tab-dev-ssh', ...Array.from({ length: 7 }, (_, k) => `app-tab-join.none-${k}`)];
  for (const id of ids) {
    const w = await whole(page, id);
    expect(w.cut, `${id} ${JSON.stringify(w)}`).toBe(false);
  }
  const list = page.getByTestId('app-tabs');
  expect(await list.evaluate((e) => e.scrollWidth > e.clientWidth)).toBe(true);
  const wide = await page.evaluate(() => ({ page: document.documentElement.scrollWidth, window: innerWidth }));
  expect(wide.page, JSON.stringify(wide)).toBeLessThanOrEqual(wide.window);
  // The selected tab is in view, and stays so as the keys move the selection to the ends.
  expect((await whole(page, 'app-tab-dev-ssh')).inView).toBe(true);
  await page.getByTestId('app-tab-dev-ssh').focus();
  await page.keyboard.press('End');
  await expect(page.getByTestId('app-tab-join.none-6')).toHaveAttribute('aria-selected', 'true');
  await expect.poll(async () => (await whole(page, 'app-tab-join.none-6')).inView).toBe(true);
  expect((await whole(page, 'app-tab-dev-ssh')).inView).toBe(false);
  await page.keyboard.press('Home');
  await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('aria-selected', 'true');
  await expect.poll(async () => (await whole(page, 'app-tab-dev-ssh')).inView).toBe(true);
  await expect(ssh).toBeVisible();

  // Closing a tab that isn't selected, by its ×: the selection and the focus stay where they were,
  // in the session or on its tab.
  await panelElement(ssh).click();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await page.getByTestId('app-tab-close-join.none-3').click();
  await expect(tabs).toHaveCount(7);
  await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('aria-selected', 'true');
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await page.getByTestId('app-tab-dev-ssh').focus();
  await page.getByTestId('app-tab-close-join.none-5').click();
  await expect(tabs).toHaveCount(6);
  await expect(page.getByTestId('app-tab-dev-ssh')).toBeFocused();
  // With the focus nowhere before the click, the selected tab takes it.
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.getByTestId('app-tab-close-join.none-0').click();
  await expect(tabs).toHaveCount(5);
  await expect(page.getByTestId('app-tab-dev-ssh')).toBeFocused();
  await expect(page).toHaveURL(appUrl('targets/dev-ssh'));
  await expect(ssh).toBeVisible();
  // The selected tab's ×: the next session's, as before.
  await page.getByTestId('app-tab-close-dev-ssh').click();
  await expect(tabs).toHaveCount(4);
  await expect.poll(() => page.evaluate(() => document.activeElement !== document.body && document.activeElement !== null)).toBe(true);
});

/** The bar's height, the screen's box (the terminal's), the tab list's room for its tabs and the
 * scrollbar's, and the top of the selected tab's label. */
async function barAndScreen(p: Locator): Promise<{ bar: number; top: number; height: number; scrollbar: number; label: number }> {
  return panelElement(p).evaluate((e) => {
    const r = e.getBoundingClientRect();
    const list = document.querySelector('[data-testid="app-tabs"]') as HTMLElement;
    const label = document.querySelector('[role="tab"][aria-selected="true"] .ds-tab-label')!.getBoundingClientRect();
    return { bar: document.querySelector('.workspace-bar')!.getBoundingClientRect().height, top: r.top, height: r.height, scrollbar: list.offsetHeight - list.clientHeight, label: label.top };
  });
}

// Playwright's headless Chromium hides scrollbars; on Linux and on Windows a Chromium's take room
// on the page. This test's own Chromium draws them, as a person's does.
test("the bar keeps its height when the tabs start to scroll, so the screen isn't resized; the wheel, a resize and a close move the list as a person expects @app", async () => {
  const executablePath = process.env['SALSA_CHROMIUM'];
  const browser = await chromium.launch({
    ...(executablePath ? { executablePath } : {}),
    args: ['--disable-audio-output'],
    ignoreDefaultArgs: ['--hide-scrollbars'],
  });
  try {
    const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, ignoreHTTPSErrors: true });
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

    await page.goto(appUrl('targets/dev-ssh'));
    const ssh = panel(page, 'dev-ssh');
    await panelOpen(ssh);
    const list = page.getByTestId('app-tabs');
    const tabs = list.getByRole('tab');
    const one = await barAndScreen(ssh);
    for (let k = 0; k < 7; k += 1) await goInPlace(page, `/app/sessions/none-${k}?kind=terminal`);
    await expect(tabs).toHaveCount(8);
    await page.getByTestId('app-tab-dev-ssh').click();
    await expect(ssh).toBeVisible();
    expect(await list.evaluate((e) => e.scrollWidth > e.clientWidth)).toBe(true);
    // The bar, the screen and the tabs' labels are where they were with one tab: no scrollbar
    // takes the bar's height, or is drawn over the tabs.
    const eight = await barAndScreen(ssh);
    expect(eight, JSON.stringify({ one, eight })).toEqual({ ...one, scrollbar: 0 });

    // The wheel scrolls the list sideways, and the page not at all.
    const before = await list.evaluate((e) => e.scrollLeft);
    await list.hover();
    await page.mouse.wheel(0, 300);
    await expect.poll(() => list.evaluate((e) => e.scrollLeft)).toBeGreaterThan(before);
    expect(await page.evaluate(() => scrollY)).toBe(0);
    // Closing the last tab, scrolled to, leaves the list there: it doesn't jump back to the
    // selected one.
    await page.mouse.wheel(0, 3000);
    await expect.poll(async () => (await whole(page, 'app-tab-join.none-6')).inView).toBe(true);
    await page.getByTestId('app-tab-close-join.none-6').click();
    await expect(tabs).toHaveCount(7);
    expect((await whole(page, 'app-tab-join.none-5')).inView).toBe(true);
    expect((await whole(page, 'app-tab-dev-ssh')).inView).toBe(false);
    // A narrower window brings the selected tab back into view.
    await page.setViewportSize({ width: 1000, height: 800 });
    await expect.poll(async () => (await whole(page, 'app-tab-dev-ssh')).inView).toBe(true);
    await page.setViewportSize({ width: 1280, height: 800 });
    // As the tabs stop scrolling, the screen keeps its size.
    for (const k of [5, 4, 3, 2, 1, 0]) {
      await page.getByTestId(`app-tab-close-join.none-${k}`).click();
    }
    await expect(tabs).toHaveCount(1);
    expect(await barAndScreen(ssh)).toEqual(one);
    await context.close();
  } finally {
    await browser.close();
  }
});

/** Holds each launch (the first step of a ticket) until `release` is called; from then on its
 * handler lets each one through. */
async function holdLaunches(page: Page): Promise<{ release: () => Promise<void> }> {
  const held: Route[] = [];
  let open = false;
  const handler = async (route: Route) => {
    if (open) await route.continue();
    else held.push(route);
  };
  await page.route('**/api/v1/launches', handler);
  return {
    release: async () => {
      open = true;
      for (const route of held.splice(0)) await route.continue();
    },
  };
}

test("connecting, reconnecting and ended show over the screen, in both themes, and axe finds nothing there @app", async ({ browser }) => {
  test.setTimeout(120_000);
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of ['light', 'dark'] as const) {
    const page = await themed(browser, theme);
    await page.setViewportSize({ width: 1280, height: 800 });
    // Connecting: the skeleton, with the target's name, until the session opens.
    const launches = await holdLaunches(page);
    await page.goto(appUrl('targets/dev-ssh'));
    const ssh = panel(page, 'dev-ssh');
    const skeleton = ssh.getByTestId('app-session-skeleton');
    await expect(skeleton).toBeVisible();
    await expect(skeleton).toHaveText('Connecting to dev-ssh…');
    await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('data-status', 'connecting');
    await check(page, 'connecting', theme);
    await launches.release();
    await panelOpen(ssh);
    await expect(skeleton).toHaveCount(0);
    await check(page, 'open', theme);

    // Reconnecting: a line over the screen, which still shows.
    const again = await holdLaunches(page);
    await dropConnection(ssh);
    const line = ssh.getByTestId('app-session-reconnecting');
    await expect(line).toBeVisible();
    await expect(line).toHaveText('Reconnecting…');
    await expect(panelElement(ssh)).toBeVisible();
    const screen = (await panelElement(ssh).boundingBox())!;
    const over = (await line.boundingBox())!;
    expect(over.height * over.width).toBeLessThan((screen.height * screen.width) / 10);
    await check(page, 'reconnecting', theme);
    await again.release();
    await panelOpen(ssh);
    await expect(line).toHaveCount(0);

    // Ended: what ended it, with Reopen, which has the keyboard; Reopen opens a new session.
    await panelElement(ssh).click();
    await page.keyboard.type('exit');
    await page.keyboard.press('Enter');
    const ended = ssh.getByTestId('app-session-ended');
    await expect(ended).toBeVisible({ timeout: 10_000 });
    await expect(ssh.getByTestId('app-session-ended-title')).toHaveText('The session on dev-ssh ended.');
    await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('data-status', 'closed');
    await expect(ssh.getByTestId('app-session-reconnect')).toBeFocused();
    // A person's own session offers Reopen, never an agent run's steps.
    await expect(ssh.getByTestId('app-session-steps')).toHaveCount(0);
    await check(page, 'ended', theme);
    // The last screen stays under it, to be read and clicked (its text selected, its markers).
    await expect(panelElement(ssh)).toBeVisible();
    await panelElement(ssh).click();
    await expect.poll(() => focused(page)).toBe('app-session-terminal');
    // A failed reopen: the card says why.
    await page.route('**/api/v1/launches', (route) =>
      route.fulfill({
        status: 503,
        contentType: 'application/problem+json',
        body: JSON.stringify({ type: 'about:blank', title: 'unavailable', status: 503, code: 'unavailable', detail: 'unavailable', retryable: false }),
      }),
    );
    await ssh.getByTestId('app-session-reconnect').click();
    await expect(ssh.getByTestId('app-session-ended-title')).toHaveText('The session on dev-ssh failed.', { timeout: 15_000 });
    await expect(ended.getByTestId('app-session-error')).toBeVisible();
    await expect(ended.getByTestId('app-session-error')).not.toHaveText('');
    await check(page, 'failed', theme);
    await page.unroute('**/api/v1/launches');
    await ssh.getByTestId('app-session-reconnect').click();
    await panelOpen(ssh);
    await expect(ended).toHaveCount(0);
    await page.context().close();
  }
  expect(found).toEqual([]);
});
