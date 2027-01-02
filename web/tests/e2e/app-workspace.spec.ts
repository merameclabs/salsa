// The app's workspace on the `--dev`
// server. Several sessions open at once, each a tab; switched by clicks and by keys; a background
// desktop told it is hidden; sessions that outlive navigation; a dropped connection; a join link in
// a second window; and every request an operation of the contract.

import { readFileSync } from 'node:fs';

import { type Locator, expect, test } from '@playwright/test';

import {
  appUrl,
  audited,
  dropConnection,
  expectTitle,
  focusLog,
  focused,
  openFromHome,
  panel,
  panelDrawn,
  panelElement,
  panelOpen,
  panelPoint,
  panelStatus,
  PROMPT,
  recordFocus,
  screenText,
  sessionLines,
  sessionStats,
  typeLine,
} from './app-helpers.ts';
import { counts, laidOut, measure } from './app-overflow-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, grantClipboard, rdpDesktopFor, typeKeys } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktops: Desktop[] = [];
test.afterEach(async ({ page }, info) => {
  // A test that recorded the focus (`recordFocus`) and failed says where the focus went.
  if (info.status !== info.expectedStatus && (await page.evaluate(() => '__salsaFocusLog' in window).catch(() => false))) {
    const log = await focusLog(page);
    console.log(`${info.title}: the focus, as it moved:\n${log}`);
    await info.attach('focus-log', { body: log, contentType: 'text/plain' });
  }
  await Promise.all(desktops.map((d) => d.done()));
  desktops = [];
});

/** The chord's keys, as Playwright presses them. */
const CHORD = 'Control+Alt+Shift+Enter';

/** The gateway's view of a desktop viewer's visibility: a passthrough viewer's is
 * `video.primary.visibility`, a V viewer's its slot's (`video.slots[].visibility`). */
async function viewerVisibility(page: import('@playwright/test').Page, id: string): Promise<string | undefined> {
  const video = (await sessionStats(page, id))['video'];
  return video?.['primary']?.['visibility'] ?? video?.['slots']?.[0]?.['visibility'];
}

/** Records the page's keyboard lock (Chromium's `navigator.keyboard.lock()` and `unlock()`) in
 * `window.__keyboardLock`, before the page loads: whether it is held, and each call. */
async function recordKeyboardLock(page: import('@playwright/test').Page): Promise<void> {
  await page.addInitScript(() => {
    type Api = { lock?: (codes?: string[]) => Promise<void>; unlock?: () => void };
    const record = { locked: false, calls: [] as string[] };
    (window as unknown as { __keyboardLock: typeof record }).__keyboardLock = record;
    const keyboard = (navigator as { keyboard?: Api }).keyboard;
    if (keyboard === undefined) return;
    const lock = keyboard.lock?.bind(keyboard);
    const unlock = keyboard.unlock?.bind(keyboard);
    keyboard.lock = async (codes?: string[]) => {
      await lock?.(codes);
      record.locked = true;
      record.calls.push('lock');
    };
    keyboard.unlock = () => {
      unlock?.();
      record.locked = false;
      record.calls.push('unlock');
    };
  });
}

/** The page's keyboard lock, as `recordKeyboardLock` saw it. */
function keyboardLock(page: import('@playwright/test').Page): Promise<{ locked: boolean; calls: string[] }> {
  return page.evaluate(() => (window as unknown as { __keyboardLock: { locked: boolean; calls: string[] } }).__keyboardLock);
}

/** Waits until terminal session `id`'s screen holds `text`. */
async function terminalShows(page: import('@playwright/test').Page, id: string, text: string): Promise<void> {
  await expect.poll(() => sessionLines(page, id), { timeout: 10_000 }).toContain(text);
}

test('three sessions open at once in tabs, and each is still right after the others had the focus @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const [vnc, rdp] = await Promise.all([desktopFor(state), rdpDesktopFor(state)]);
  desktops = [vnc, rdp];

  // Three targets from home, each a tab; the last selected.
  await recordKeyboardLock(page);
  await recordFocus(page);
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await openFromHome(page, vnc.target);
  await openFromHome(page, rdp.target);
  const tabs = page.getByTestId('app-tabs');
  await expect(tabs).toHaveAttribute('role', 'tablist');
  await expect(tabs).toHaveAccessibleName('Sessions');
  await expect(tabs.getByRole('tab')).toHaveCount(3);
  await expect(page.getByTestId('app-nav-sessions')).toHaveText('Sessions (3)');
  const tab = (name: string) => page.getByTestId(`app-tab-${name}`);
  await expect(tab(rdp.target)).toHaveAttribute('aria-selected', 'true');
  const ssh = panel(page, 'dev-ssh');
  const v = panel(page, vnc.target);
  const r = panel(page, rdp.target);
  await panelOpen(r, 30_000);
  await panelDrawn(r);
  // The background tabs' elements are hidden, and their sessions open all the same.
  await expect(panelElement(ssh)).toHaveAttribute('hidden', '');
  await expect(panelElement(v)).toHaveAttribute('hidden', '');
  await expect(panelElement(r)).not.toHaveAttribute('hidden');
  await expect(tab('dev-ssh')).toHaveAttribute('data-status', 'open');
  await expect(tab(vnc.target)).toHaveAttribute('data-status', 'open');
  const sshId = (await panelStatus(ssh)).session!;
  const vncId = (await panelStatus(v)).session!;

  // The vnc desktop is in the background: hidden, as a hidden page is.
  await expect.poll(() => viewerVisibility(page, vncId), { timeout: 10_000 }).toBe('hidden');
  const rdpId = (await panelStatus(r)).session!;
  await expect.poll(() => viewerVisibility(page, rdpId), { timeout: 10_000 }).toBe('visible');

  // By a click: dev-ssh's tab, then its terminal takes keys.
  await tab('dev-ssh').click();
  await expect(page).toHaveURL(appUrl('targets/dev-ssh'));
  await expect(ssh).toBeVisible();
  await expect(r).toBeHidden();
  // Now the rdp desktop (a passthrough primary) is the background one.
  await expect.poll(() => viewerVisibility(page, rdpId), { timeout: 10_000 }).toBe('hidden');
  await panelElement(ssh).click();
  await page.keyboard.type(`printf 'one-%s\\n' $((6*7))`);
  await page.keyboard.press('Enter');
  await terminalShows(page, sshId, '\none-42');

  // By keys: dev-rdp by a click, its desktop clicked; the chord puts the focus on Full screen;
  // Shift+Tab past Ask, Files and Agent reaches its tab; ArrowLeft selects dev-vnc, whose picture shows;
  // Enter gives it the keyboard.
  await tab(rdp.target).click();
  const rdpAt = await panelPoint(r, 200, 100);
  await page.mouse.click(rdpAt.x, rdpAt.y);
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await expect(r.getByTestId('app-session-ask')).toBeVisible({ timeout: 15_000 });
  await page.keyboard.press(CHORD);
  await expect(r.getByTestId('app-session-fullscreen')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(r.getByTestId('app-session-ask')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(r.getByTestId('app-session-files')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(r.getByTestId('app-session-agent')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(tab(rdp.target)).toBeFocused();
  await page.keyboard.press('ArrowLeft');
  await expect(tab(vnc.target)).toBeFocused();
  await expect(tab(vnc.target)).toHaveAttribute('aria-selected', 'true');
  await expect(v).toBeVisible();
  await expect(panelElement(v)).not.toHaveAttribute('hidden');
  await panelDrawn(v);
  await expect.poll(() => viewerVisibility(page, vncId), { timeout: 10_000 }).toBe('visible');
  await page.keyboard.press('Enter');
  await expect.poll(() => page.evaluate(() => document.activeElement?.closest('[data-testid^="app-panel-"]')?.getAttribute('data-testid'))).toBe(
    `app-panel-${vnc.target}`,
  );
  // The vnc xterm takes the keys (under the pointer, so click it there first).
  const vncAt = await panelPoint(v, 200, 100);
  await page.mouse.click(vncAt.x, vncAt.y);
  await typeKeys(page, 'echo two > two.txt');
  await page.keyboard.press('Enter');
  await fileHolds(vnc.vnc, 'two.txt', 'two', 5000);

  // The rdp desktop, after the others had the focus, takes keys too.
  await tab(rdp.target).click();
  const again = await panelPoint(r, 200, 100);
  await page.mouse.click(again.x, again.y);
  await typeKeys(page, 'echo three > three.txt');
  await page.keyboard.press('Enter');
  await fileHolds(rdp.vnc, 'three.txt', 'three', 5000);

  // And dev-ssh: its screen still has what was typed, and typing works.
  await tab('dev-ssh').click();
  await panelElement(ssh).click();
  expect(await sessionLines(page, sshId)).toContain('one-42');
  await page.keyboard.type(`printf 'four-%s\\n' $((2*2))`);
  await page.keyboard.press('Enter');
  await terminalShows(page, sshId, '\nfour-4');

  // The demo's step 8: dev-rdp in full screen; Escape reaches the desktop and full screen stays;
  // the chord ends it, and Full screen has the focus again once the browser has left it.
  await tab(rdp.target).click();
  await r.getByTestId('app-session-fullscreen').click();
  const fullscreen = () => page.evaluate(() => (document.fullscreenElement as HTMLElement | null)?.dataset['testid'] ?? null);
  await expect.poll(fullscreen).toBe('app-session-desktop');
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(300);
  expect(await fullscreen()).toBe('app-session-desktop');
  expect((await keyboardLock(page)).locked).toBe(true);
  await page.keyboard.press(CHORD);
  await expect.poll(fullscreen).toBeNull();
  await expect(r.getByTestId('app-session-fullscreen')).toBeFocused();
  expect(await keyboardLock(page)).toEqual({ locked: false, calls: ['lock', 'unlock'] });

  // The same for a terminal: the chord ends dev-ssh's own full screen, and Full
  // screen has the focus, with its ring.
  await tab('dev-ssh').click();
  await ssh.getByTestId('app-session-fullscreen').click();
  await expect.poll(fullscreen).toBe('app-session-terminal');
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  // The page's second full screen keeps its keyboard lock: the first session's, ended, leaves it
  // alone, so a short Escape reaches the shell rather than ending full screen.
  await page.waitForTimeout(300);
  expect(await keyboardLock(page)).toEqual({ locked: true, calls: ['lock', 'unlock', 'lock'] });
  await page.keyboard.press(CHORD);
  await expect.poll(fullscreen).toBeNull();
  await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();
  expect(await ssh.getByTestId('app-session-fullscreen').evaluate((e) => e.matches(':focus-visible'))).toBe(true);
  expect(await keyboardLock(page)).toEqual({ locked: false, calls: ['lock', 'unlock', 'lock', 'unlock'] });

  // And back to dev-rdp, whose full screen comes after the terminal's: locked again.
  await tab(rdp.target).click();
  await r.getByTestId('app-session-fullscreen').click();
  await expect.poll(fullscreen).toBe('app-session-desktop');
  await page.waitForTimeout(300);
  expect((await keyboardLock(page)).locked).toBe(true);
  await page.keyboard.press(CHORD);
  await expect.poll(fullscreen).toBeNull();
  expect((await keyboardLock(page)).locked).toBe(false);
});

/** Holds the page's timers and animation frames from `hold()` until `release()`, from its first
 * document on: what a busy page does to the work it puts after paint (Preact's passive effects), which
 * it runs after the input that came meanwhile. */
async function holdTimers(page: import('@playwright/test').Page): Promise<{ hold: () => Promise<void>; release: () => Promise<void> }> {
  await page.addInitScript(() => {
    const setTimer = window.setTimeout.bind(window);
    const frame = window.requestAnimationFrame.bind(window);
    const held = { on: false, waiting: [] as (() => void)[], setTimer, frame };
    (window as unknown as { __held: typeof held }).__held = held;
    (window as unknown as { setTimeout: unknown }).setTimeout = (fn: TimerHandler, ms?: number, ...args: unknown[]) => {
      if (!held.on) return setTimer(fn, ms, ...args);
      held.waiting.push(() => setTimer(fn, ms, ...args));
      return 0;
    };
    window.requestAnimationFrame = (fn) => {
      if (!held.on) return frame(fn);
      held.waiting.push(() => frame(fn));
      return 0;
    };
  });
  type Held = { on: boolean; waiting: (() => void)[]; setTimer: typeof setTimeout; frame: typeof requestAnimationFrame };
  return {
    // Held from now on; what was set before it has run (a timer of 0 ms runs after those set before it).
    hold: () =>
      page.evaluate(() => {
        const held = (window as unknown as { __held: Held }).__held;
        held.on = true;
        return new Promise<void>((done) => held.setTimer(done, 0));
      }),
    // What was held, set again in its order; then waits until it has run: a frame's callbacks run in
    // the order they were asked for, and a timer then set for 0 ms runs after those set before it.
    release: () =>
      page.evaluate(() => {
        const held = (window as unknown as { __held: Held }).__held;
        held.on = false;
        for (const set of held.waiting.splice(0)) set();
        return new Promise<void>((done) => held.frame(() => held.setTimer(() => held.frame(() => held.setTimer(done, 0)), 0)));
      }),
  };
}

test("a tab the arrows select keeps the focus when the last tab's selection was still being settled @app", async ({ page }) => {
  // The shell's focus after a navigation is a passive effect, which a busy page runs late. The
  // ArrowRight that selects the next tab came while the click's effect still waited: the click's
  // effect read the arrow's request for the focus to stay, and the arrow's then put it on the heading
  // and into the session.
  test.setTimeout(60_000);
  const vnc = await desktopFor(env('SALSA_E2E_STATE'));
  desktops = [vnc];
  await recordFocus(page);
  const timers = await holdTimers(page);
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await openFromHome(page, vnc.target);
  const tab = (name: string) => page.getByTestId(`app-tab-${name}`);
  const v = panel(page, vnc.target);
  await panelOpen(panel(page, 'dev-ssh'));
  await panelOpen(v);
  await panelDrawn(v);

  await timers.hold();
  await tab('dev-ssh').click();
  await expect(tab('dev-ssh')).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect(tab(vnc.target)).toHaveAttribute('aria-selected', 'true');
  await timers.release();
  await expect(tab(vnc.target)).toBeFocused();
  await expect(v).toBeVisible();
  await expect(page).toHaveURL(appUrl(`targets/${vnc.target}`));
});

test('a session stays open while the person goes home and back, and closing its tab closes it @app', async ({ page }) => {
  test.setTimeout(60_000);
  const state = env('SALSA_E2E_STATE');
  const vnc = await desktopFor(state);
  desktops = [vnc];
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  const sshId = (await panelStatus(ssh)).session!;

  // Back: home, the session open behind it; the banner's link returns to it.
  await page.goBack();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.locator('main h1')).toBeFocused();
  const sessions = page.getByTestId('app-nav-sessions');
  await expect(sessions).toHaveText('Sessions (1)');
  await expect(sessions).toHaveAttribute('href', '/app/targets/dev-ssh');
  await expect(sessions).not.toHaveAttribute('aria-current', 'page');
  await expect(panelElement(ssh)).toHaveAttribute('hidden', '');
  expect((await panelStatus(ssh)).status).toBe('open');
  // Forward: the session still open, the focus in it.
  await page.goForward();
  await expect(ssh).toBeVisible();
  await expect(sessions).toHaveAttribute('aria-current', 'page');
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  expect((await panelStatus(ssh)).session).toBe(sshId);
  // Home again, then the banner's link.
  await page.getByTestId('app-nav-targets').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await sessions.click();
  await expect(ssh).toBeVisible();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');

  // A second tab; Delete on it closes it (its session closed), and dev-ssh is selected with the
  // focus in its element.
  await openFromHome(page, vnc.target);
  const v = panel(page, vnc.target);
  await panelOpen(v);
  const vncId = (await panelStatus(v)).session!;
  await expect(sessions).toHaveText('Sessions (2)');
  await page.getByTestId(`app-tab-${vnc.target}`).focus();
  await page.keyboard.press('Delete');
  await expect(page.getByTestId(`app-tab-${vnc.target}`)).toHaveCount(0);
  await expect(v).toHaveCount(0);
  await expect(page).toHaveURL(appUrl('targets/dev-ssh'));
  await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('aria-selected', 'true');
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await expect.poll(() => audited(state, 'session.closed', vncId), { timeout: 10_000 }).toBe(true);
  await expect(sessions).toHaveText('Sessions (1)');

  // Close on the last: home, with the focus in the search; its session closed; no Sessions link.
  await ssh.getByTestId('app-session-menu').click();
  await ssh.getByTestId('app-session-close').click();
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
  await expect(sessions).toHaveCount(0);
  await expect.poll(() => audited(state, 'session.closed', sshId), { timeout: 10_000 }).toBe(true);
});

test('a dropped connection shows as reconnecting in its tab and its bar, and the session comes back @app', async ({ page }) => {
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  const id = (await panelStatus(ssh)).session!;
  const tab = page.getByTestId('app-tab-dev-ssh');
  await expect(tab).toHaveAttribute('data-status', 'open');
  await expect(tab).toHaveAccessibleName('dev-ssh');
  // Record each status the tab and the bar show, so a quick resume isn't missed.
  await page.evaluate(() => {
    const seen: string[] = [];
    (window as unknown as { __seen: string[] }).__seen = seen;
    const t = document.querySelector('[data-testid="app-tab-dev-ssh"]')!;
    const bar = document.querySelector('[data-testid="app-panel-dev-ssh"] [data-testid="app-session-status"]')!;
    new MutationObserver(() => seen.push(`tab:${t.getAttribute('data-status')}:${t.textContent}`)).observe(t, { attributes: true, subtree: true, characterData: true, childList: true });
    new MutationObserver(() => seen.push(`bar:${bar.textContent}`)).observe(bar, { subtree: true, characterData: true, childList: true });
  });
  await dropConnection(ssh);
  await expect
    .poll(() => page.evaluate(() => (window as unknown as { __seen: string[] }).__seen))
    .toEqual(expect.arrayContaining(['tab:reconnecting:dev-ssh, reconnecting', 'bar:Reconnecting…']));
  await panelOpen(ssh);
  await expect(tab).toHaveAttribute('data-status', 'open');
  await expect(tab).toHaveAccessibleName('dev-ssh');
  // The same session, and typing works.
  expect((await panelStatus(ssh)).session).toBe(id);
  await panelElement(ssh).click();
  await page.keyboard.type(`printf 'back-%s\\n' $((3*3))`);
  await page.keyboard.press('Enter');
  await expect.poll(() => sessionLines(page, id), { timeout: 10_000 }).toContain('\nback-9');
});

test('a join link opens the session in a second window as a viewer, and the opener sees who watches @app', async ({ page, context }) => {
  await grantClipboard(context, salsaUrl());
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  const id = (await panelStatus(ssh)).session!;

  // Copy join link: the toast shows it, and the clipboard holds it.
  await ssh.getByTestId('app-session-menu').click();
  await ssh.getByTestId('app-session-menu-copy-link').click();
  const link = `${salsaUrl()}/app/sessions/${id}?kind=terminal`;
  const toast = ssh.getByTestId('app-toast').filter({ hasText: 'Join link copied' });
  await expect(toast).toHaveText(new RegExp(`Join link copied: ${link.replace(/[.?]/g, '\\$&')}`));
  await expect(toast).toHaveAttribute('data-kind', 'link');
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(link);

  // A second page of the context (the same person, another window) opens it: a viewer.
  const second = await context.newPage();
  await second.goto(link);
  // --dev's person reads the live sessions (an admin does), so the joined one is named by what it
  // is: its target and who opened it. (Someone who doesn't sees `Session ID`: app-live.spec.ts.)
  await expect(second.getByTestId('app-session-target')).toHaveText('dev-ssh (dev)');
  await expectTitle(second, 'dev-ssh (dev) · Salsa');
  const joined = panel(second, `join.${id}`);
  await panelOpen(joined);
  await expect(second.getByTestId(`app-tab-join.${id}`)).toHaveAttribute('aria-selected', 'true');
  await joined.getByTestId('app-session-menu').click();
  await joined.getByTestId('app-session-details').click();
  await expect(joined.getByTestId('app-details-role')).toHaveText('Watching');
  await expect(joined.getByTestId('app-details-session')).toHaveText(id);

  // The opener: Watching (2), and a toast that dev started watching.
  await expect(ssh.getByTestId('app-session-watchers')).toHaveText(/^Watching \(2\): /);
  await expect(ssh.getByTestId('app-session-watchers')).toContainText('(in control, you)');
  const watching = ssh.getByTestId('app-toast').filter({ hasText: 'started watching' });
  await expect(watching).toHaveText(/dev started watching/);
  await expect(watching).toHaveAttribute('data-kind', 'watching');
  // The joiner lists both, and announces no one: the list came with its attachment,
  // and the one already there didn't start watching.
  await expect(joined.getByTestId('app-session-watchers')).toHaveText(/^Watching \(2\): /);
  await expect(joined.getByTestId('app-session-watchers')).toContainText('(you)');
  await expect(joined.getByTestId('app-toast').filter({ hasText: 'started watching' })).toHaveCount(0);

  // A link without its kind, or with a wrong one, is not found.
  await second.goto(`${salsaUrl()}/app/sessions/${id}`);
  await expect(second.getByTestId('app-not-found-view')).toBeVisible();
  await second.goto(`${salsaUrl()}/app/sessions/${id}?kind=ssh`);
  await expect(second.getByTestId('app-not-found-view')).toBeVisible();
  // A join of the wrong kind fails, and its bar keeps no watchers from the attachment
  // that failed.
  await second.goto(`${salsaUrl()}/app/sessions/${id}?kind=desktop`);
  const wrong = panel(second, `join.${id}`);
  await expect(wrong.getByTestId('app-session-error')).toHaveAttribute('data-code', 'wrong_kind', { timeout: 15_000 });
  await expect(wrong.getByTestId('app-session-watchers')).toHaveCount(0);
  await second.close();
  await expect(ssh.getByTestId('app-session-watchers')).toBeHidden({ timeout: 10_000 });
});

test('a viewer narrower than the controller scrolls sideways to every column of its terminal @app', async ({ page, context }) => {
  // The controller's window is a desktop's: its terminal fits its box, and holds a line whose last
  // characters are in its last column.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  const id = (await panelStatus(ssh)).session!;
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await typeLine(page, "printf '%*s\\n' \"$(stty size | cut -d' ' -f2)\" EDGE-$((6*7))");
  await expect.poll(() => screenText(page)).toMatch(/ EDGE-42\n/);
  const controller = await box(panelElement(ssh));
  expect(controller.overflowX).toBe('hidden');
  expect(controller.scroll).toBeLessThanOrEqual(controller.client);

  // A viewer's window is a tablet's: its box is narrower than the controller's terminal, which
  // keeps its size, and the box scrolls to it (the viewer's size isn't the controller's to change).
  const second = await context.newPage();
  await second.setViewportSize({ width: 768, height: 800 });
  await second.goto(`${salsaUrl()}/app/sessions/${id}?kind=terminal`);
  const joined = panel(second, `join.${id}`);
  await panelOpen(joined);
  await expect.poll(() => screenText(second)).toMatch(/ EDGE-42\n/);
  const viewer = await box(panelElement(joined));
  expect(viewer.canvas).toBe(controller.canvas);
  expect(viewer.overflowX).toBe('auto');
  expect(viewer.scroll).toBeGreaterThan(viewer.client);
  // Down, it scrolls only as far as the terminal goes (the sideways scrollbar takes a row's room):
  // nothing else in the box (the typeahead overlay, not drawn on) adds blank below it.
  expect(viewer.scrollHeight).toBeLessThanOrEqual(Math.max(viewer.clientHeight, viewer.canvasBottom));
  // Nothing on the page is cut off (`browser overflow --here`): the terminal's box scrolls, which
  // counts only from a desktop's width.
  await second.evaluate(laidOut);
  const found = (await second.evaluate(measure)).found.filter((f) => counts(f, 768));
  expect(found).toEqual([]);

  // A sideways wheel over the terminal scrolls its box to the end, where the last column shows.
  const at = await panelElement(joined).boundingBox();
  await second.mouse.move(at!.x + at!.width / 2, at!.y + at!.height / 2);
  await second.mouse.wheel(viewer.scroll, 0);
  await expect.poll(async () => (await box(panelElement(joined))).left).toBe(viewer.scroll - viewer.client);
  const end = await box(panelElement(joined));
  expect(end.canvasRight).toBeLessThanOrEqual(end.right + 1);
  // The last column is drawn: its cell on the line's row holds the 2 of EDGE-42, more than one
  // colour (the renderer once left the right 14 px of a joined viewer's rows blank).
  const row = (await screenText(second)).split('\n').findIndex((line) => line.endsWith(' EDGE-42'));
  expect(row).toBeGreaterThanOrEqual(0);
  expect(await lastCellColours(panelElement(joined), row)).toBeGreaterThan(1);
  // ... and the wheel up and down is still the scrollback's: it doesn't scroll the box back.
  await second.mouse.wheel(0, -100);
  expect((await box(panelElement(joined))).left).toBe(end.left);

  // The viewer's join resized nothing: the controller's terminal is as it was.
  expect((await box(panelElement(ssh))).canvas).toBe(controller.canvas);

  // A viewer as wide as the controller has the whole terminal in its box: it doesn't scroll at all.
  await second.setViewportSize({ width: 1280, height: 800 });
  await expect.poll(async () => (await box(panelElement(joined))).client).toBeGreaterThanOrEqual(controller.canvas);
  const wide = await box(panelElement(joined));
  expect(wide.canvasBottom).toBeLessThanOrEqual(wide.clientHeight);
  expect([wide.scroll, wide.scrollHeight]).toEqual([wide.client, wide.clientHeight]);
  await second.close();
});

/** How many colours the drawing surface of terminal `element` has in the last cell of `row`. */
function lastCellColours(element: Locator, row: number): Promise<number> {
  return element.evaluate((e, row) => {
    const c = e.shadowRoot!.querySelector<HTMLCanvasElement>('canvas[part="screen"]')!;
    const { cols, rows } = (e as unknown as { size: { cols: number; rows: number } }).size;
    const [w, h] = [c.width / cols, c.height / rows];
    const data = c.getContext('2d')!.getImageData(Math.round((cols - 1) * w), Math.round(row * h), Math.floor(w), Math.floor(h)).data;
    const colours = new Set<number>();
    for (let i = 0; i < data.length; i += 4) colours.add((data[i]! << 16) | (data[i + 1]! << 8) | data[i + 2]!);
    return colours.size;
  }, row);
}

/** A terminal element's box (its shadow root's `.session`): how it overflows sideways, its width and
 * what it holds, how far it is scrolled, and its drawing surface's width and right edge against its
 * own; its height and what it holds, and where its drawing surface ends in it (CSS px). */
async function box(element: Locator): Promise<{
  overflowX: string;
  client: number;
  scroll: number;
  left: number;
  canvas: number;
  right: number;
  canvasRight: number;
  clientHeight: number;
  scrollHeight: number;
  canvasBottom: number;
}> {
  return element.evaluate((e) => {
    const b = e.shadowRoot!.querySelector<HTMLElement>('.session')!;
    const screen = b.querySelector<HTMLCanvasElement>('canvas[part="screen"]')!;
    const c = screen.getBoundingClientRect();
    const r = b.getBoundingClientRect();
    return {
      clientHeight: b.clientHeight,
      scrollHeight: b.scrollHeight,
      canvasBottom: Math.ceil(c.bottom - r.top + b.scrollTop),
      overflowX: getComputedStyle(b).overflowX,
      client: b.clientWidth,
      scroll: b.scrollWidth,
      left: Math.round(b.scrollLeft),
      canvas: Math.round(c.width),
      right: r.left + b.clientWidth,
      canvasRight: c.right,
    };
  });
}

test('an rdp desktop that connects while its tab is hidden asks for its size once the tab shows @app', async ({ page }) => {
  test.setTimeout(60_000);
  const rdp = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktops = [rdp];
  await page.goto(appUrl());
  await openFromHome(page, rdp.target);
  const r = panel(page, rdp.target);
  await panelOpen(r, 30_000);
  // Home: the tab is hidden, and its box measures 0 x 0. Reconnecting there opens with no size.
  await page.getByTestId('app-nav-home').click();
  const el = panelElement(r);
  await expect(el).toHaveAttribute('hidden', '');
  await el.evaluate(async (e: HTMLElement & { close(): void; connect(): void }) => {
    e.close();
    await new Promise((resolve) => setTimeout(resolve, 500));
    e.connect();
  });
  await panelOpen(r, 30_000);
  // A test-only reach-in: the library's internal record of the open.
  type Internals = { session: { openRequest: unknown; ownsOpen: boolean; resizesSent: readonly unknown[] } };
  const opened = await el.evaluate((e) => {
    const s = (e as unknown as Internals).session;
    return { request: s.openRequest, owns: s.ownsOpen, sent: s.resizesSent.length };
  });
  expect(opened).toEqual({ request: null, owns: true, sent: 0 });
  // Shown again: the session still owns the desktop's size, and asks for its box.
  await page.getByTestId('app-nav-sessions').click();
  await expect(el).not.toHaveAttribute('hidden');
  await expect.poll(() => el.evaluate((e) => (e as unknown as Internals).session.resizesSent.length), { timeout: 10_000 }).toBeGreaterThan(0);
});

test('every request the workspace makes is an operation of api/openapi.json @app', async ({ page, context }) => {
  test.setTimeout(60_000);
  const state = env('SALSA_E2E_STATE');
  const vnc = await desktopFor(state);
  desktops = [vnc];
  await grantClipboard(context, salsaUrl());
  const salsa = new URL(salsaUrl()).origin;
  // The contract's operations, as app-contract.spec.ts reads them: method, and path template
  // as a pattern under the document's server.
  const doc = JSON.parse(readFileSync(new URL('../../../api/openapi.json', import.meta.url), 'utf8')) as {
    servers: { url: string }[];
    paths: Record<string, Record<string, { operationId?: string }>>;
  };
  const base = doc.servers[0]!.url;
  const ops: { id: string; method: string; path: RegExp }[] = [];
  for (const [template, item] of Object.entries(doc.paths)) {
    const pattern = template.replace(/[.*+?^$()|[\]\\]/g, '\\$&').replace(/\{[^}/]+\}/g, '[^/]+');
    for (const [method, op] of Object.entries(item)) {
      if (op.operationId !== undefined) ops.push({ id: op.operationId, method: method.toUpperCase(), path: new RegExp(`^${base}${pattern}$`) });
    }
  }
  const seen: { method: string; url: URL }[] = [];
  context.on('request', (r) => seen.push({ method: r.method(), url: new URL(r.url()) }));
  const violations: string[] = [];
  page.on('console', (m) => {
    if (/Content Security Policy|Trusted Type|TrustedScript|Refused to/i.test(m.text())) violations.push(m.text());
  });
  page.on('pageerror', (e) => violations.push(`pageerror: ${e.message}`));

  // The walks: two tabs, switched; home and back; the menu's join link; a drop and its resume; a
  // join in a second page; the preferences opened and saved unchanged; Close on each.
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  const ssh = panel(page, 'dev-ssh');
  await panelOpen(ssh);
  await openFromHome(page, vnc.target);
  await panelOpen(panel(page, vnc.target));
  await page.getByTestId('app-tab-dev-ssh').click();
  await page.goBack();
  await page.getByTestId('app-nav-sessions').click();
  await ssh.getByTestId('app-session-menu').click();
  await ssh.getByTestId('app-session-menu-copy-link').click();
  const id = (await panelStatus(ssh)).session!;
  await dropConnection(ssh);
  await panelOpen(ssh);
  const second = await context.newPage();
  await second.goto(`${salsaUrl()}/app/sessions/${id}?kind=terminal`);
  await panelOpen(panel(second, `join.${id}`));
  await second.close();
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-preferences').click();
  await expect(page.getByTestId('app-prefs-form')).toBeVisible();
  await page.getByTestId('app-prefs-save').click();
  await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');
  await page.getByTestId('app-nav-sessions').click();
  await ssh.getByTestId('app-session-menu').click();
  await ssh.getByTestId('app-session-close').click();
  await panel(page, vnc.target).getByTestId('app-session-menu').click();
  await panel(page, vnc.target).getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();

  const called = new Set<string>();
  const stray: string[] = [];
  for (const s of seen) {
    // A blob: or data: URL is the page's own object (a desktop's worker script), not a request.
    if (s.url.protocol === 'blob:' || s.url.protocol === 'data:') continue;
    if (s.url.origin !== salsa) {
      stray.push(`${s.method} ${s.url.href}`);
      continue;
    }
    const op = ops.find((o) => o.method === s.method && o.path.test(s.url.pathname));
    if (op !== undefined) called.add(op.id);
    else if (!(s.method === 'GET' && s.url.pathname.startsWith('/app/')) && s.url.pathname !== '/swp') stray.push(`${s.method} ${s.url.href}`);
  }
  expect(stray).toEqual([]);
  // `--dev`'s principal is an admin, whose home counts the live sessions (Live sessions and the audit log).
  // Agents in the app: a target's tab reads the providers for its agent panel, which finds its run
  // in what waits.
  // The shell reads the person's pending confirmations, for the Inbox;
  // And their agents' sessions, for the requests it counts, both with
  // the runs in one read that waits for a change.
  // Home reads the targets the person opened last.
  // Home's task box reads the person's targets, providers and skills (the runs view's form).
  // Home reads the folders at the top.
  // Preferences reads the person's links in chats.
  // A person’s own session reads how its files move; their own desktop, whether its policy lets
  // them Ask about it.
  expect([...called].sort()).toEqual([
    'chat_link_get', 'launch_create', 'live_session_ask_get', 'live_session_list', 'me', 'preferences_get', 'preferences_put', 'provider_list', 'recent_target_list', 'session_files', 'skill_list', 'target_get',
    'target_group_list', 'target_list', 'waiting_get',
  ]);
  expect(violations).toEqual([]);
});
