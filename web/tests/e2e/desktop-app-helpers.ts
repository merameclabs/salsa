// The desktop specs' page helpers in the app: what desktop-helpers.ts's page
// helpers ask of the old page, asked of the app's session view and its test hook
// (`window.__salsaAppTest`, through app-helpers.ts's `hookOf`). The testenvs, targets and X tools
// stay in desktop-helpers.ts, which the old page's remaining specs share.
//
// A desktop opens at its deep link, `/app/targets/NAME`, with the page's query: `?egress=` (the
// desktop's `egress`) and `?transport=`. `which` names a session as `hookOf`'s
// does (a panel's test id, `app-panel-NAME`); with none, it is the one shown.

import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { type AddressInfo, createServer } from 'node:net';
import path from 'node:path';

import { type BrowserContext, type Locator, type Page, expect } from '@playwright/test';

import type { CanvasRgb, Snapshot } from '../../packages/client/src/display/protocol.ts';
import type { DesktopDetails } from '../../packages/client/src/desktop-session.ts';
import type { DesktopPlayerView } from '../../packages/client/src/player/records-engine.ts';
import type { Egress } from '../../packages/client/src/swp/index.ts';
import type { DesktopStats } from './hook-types.ts';
import { appUrl, hookOf, openPreferences, playerHook, sessionOpen } from './app-helpers.ts';
import {
  type Vnc,
  addTarget,
  env,
  lumaPsnr,
  patchesMatchRgb,
  pngRgb,
  removeTarget,
  salsaCli,
  uniqueName,
  XTERM_MULTI_CLICK_MS,
  xtermCell,
  xwdRgb,
  xwdRgbSha256,
} from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

/** A recording's desktop player's view (the old page's `desktopPlayer()`), through the app's
 * player hook. */
export async function playerView(page: Page): Promise<DesktopPlayerView> {
  const v = await playerHook(page).desktopPlayer();
  if (v === null) throw new Error('the page has no desktop player');
  return v;
}

export function desktopStats(page: Page, which?: string): Promise<DesktopStats> {
  return hookOf(page, which).desktopStats() as Promise<DesktopStats>;
}

export function desktopSnapshot(page: Page, which?: string): Promise<Snapshot> {
  return hookOf(page, which).desktopSnapshot() as Promise<Snapshot>;
}

export function desktopRgb(page: Page, which?: string): Promise<CanvasRgb> {
  return hookOf(page, which).desktopRgb() as Promise<CanvasRgb>;
}

/** A surface pixel's centre in page coordinates. */
export function desktopPoint(page: Page, x: number, y: number, which?: string): Promise<{ x: number; y: number }> {
  return hookOf(page, which).desktopPoint(x, y);
}

/** The keys the session sent, as the hook keeps them. */
export function desktopKeys(page: Page, which?: string) {
  return hookOf(page, which).desktopKeys();
}

/** The session's presents so far. */
export function presents(page: Page, which?: string) {
  return hookOf(page, which).desktopPresents();
}

/** The session's visibility as the hook sets it: `null` follows the document again;
 * `graceMs` shortens the wait from hidden to away. */
export async function setVisibility(page: Page, state: 'visible' | 'hidden' | null, graceMs?: number, which?: string): Promise<void> {
  await hookOf(page, which).setVisibility(state, graceMs === undefined ? {} : { graceMs });
}

/** The app's query for `egress` and the rest of `query` (`?transport=wss`, `&…`): '' for none. */
export function desktopQuery(egress?: Egress, query = ''): string {
  const params = new URLSearchParams(query.replace(/^\?/, ''));
  if (egress !== undefined) params.set('egress', egress);
  const s = params.toString();
  return s === '' ? '' : `?${s}`;
}

/** The session view's desktop element. */
export function desktopElement(page: Page): Locator {
  return page.locator('[data-testid="app-session-desktop"]:not([hidden])');
}

/** Waits until the session shown is open, its desktop shown and drawn. */
export async function desktopDrawn(page: Page, timeout = 15_000): Promise<void> {
  await sessionOpen(page, timeout);
  await expect(desktopElement(page)).toBeVisible();
  await expect.poll(async () => (await desktopStats(page)).frames, { timeout: 10_000 }).toBeGreaterThan(0);
}

/** The passthrough compositor a page's desktops draw with: the WebGL2 one, the 2D one, or the
 * page's own choice by its browser's WebGL (`auto`). */
export type Compose = 'gl' | '2d' | 'auto';

const composing = new WeakMap<Page, Compose>();

/** Names the compositor of every desktop `page` opens from now on (`salsa.compose` in its storage,
 * set before each document's scripts run). */
export async function composeWith(page: Page, compose: Compose): Promise<void> {
  composing.set(page, compose);
  await page.addInitScript((c) => {
    if (c === 'auto') localStorage.removeItem('salsa.compose');
    else localStorage.setItem('salsa.compose', c);
  }, compose);
}

/** The suite's Chrome renders WebGL in software, where the page's own choice is the 2D
 * compositor. Most browsers have a GPU and compose with WebGL2, so that is what the desktop tests
 * exercise unless a test named another with `composeWith` first. */
async function composeDefault(page: Page): Promise<void> {
  if (!composing.has(page)) await composeWith(page, 'gl');
}

/** Opens `target` in the app at its deep link on the server at `base`, with `?egress=` if given
 * and the page's `query`, and waits until its desktop is open and drawn. */
export async function openDesktop(page: Page, target: string, egress?: Egress, query = '', base = salsaUrl()): Promise<void> {
  await composeDefault(page);
  await page.goto(appUrl(`targets/${encodeURIComponent(target)}${desktopQuery(egress, query)}`, base));
  await desktopDrawn(page);
}

/** Waits until the session's surface equals the X server's screen, pixel for pixel. */
export async function pixelsEqualXwd(page: Page, v: Vnc, timeout = 10_000, which?: string): Promise<void> {
  await expect
    .poll(
      async () => {
        const browser = await desktopSnapshot(page, which);
        const x = xwdRgbSha256(v);
        return browser !== null && browser.width === x.width && browser.height === x.height && browser.rgbSha256 === x.rgbSha256;
      },
      { timeout, intervals: [100, 200, 300, 500] },
    )
    .toBe(true);
}

/** Clicks into the testenv's xterm (its top left area), giving the desktop the keyboard. */
export async function clickXterm(page: Page, which?: string): Promise<void> {
  const p = await desktopPoint(page, 200, 100, which);
  await page.mouse.click(p.x, p.y);
}

/** The session's id (the hook's), or ''. */
export async function sessionId(page: Page, which?: string): Promise<string> {
  return (await hookOf(page, which).state())?.session ?? '';
}

/** The session's dev stats, from the server at `base`. */
export async function devStats(page: Page, base = salsaUrl(), which?: string): Promise<Record<string, any>> {
  const id = await sessionId(page, which);
  const response = await page.request.get(`${base}/api/dev/sessions/${id}/stats`);
  expect(response.ok()).toBe(true);
  return (await response.json()) as Record<string, any>;
}

/** The value `key` (`egress`, `display`, `keyboard`, `sound`, `transport`, `role`, `session`) of the
 * session's details, the old page's status bar's: the panel is opened if it is closed (Details is
 * the shown panel's Session menu's). */
export async function detail(page: Page, key: string): Promise<Locator> {
  const shown = page.locator('[data-testid="app-session"] .ds-tabpanel:not([hidden])');
  const toggle = shown.getByTestId('app-session-details');
  if ((await toggle.getAttribute('aria-checked')) !== 'true') {
    await shown.getByTestId('app-session-menu').click();
    await toggle.click();
  }
  await expect(toggle).toHaveAttribute('aria-checked', 'true');
  return page.locator(`[data-testid="app-details-${key}"]:visible`);
}

/** Waits until the session's desktop says it comes over `egress`: its public `details`, which the
 * session's details panel shows (the old page's status bar's `egress: NAME`). It reads the element
 * rather than opening the panel, which would shrink the desktop's box: an rdp desktop follows its
 * box, so the panel would change what the test measures. */
export async function egressShown(page: Page, egress: Egress, timeout?: number): Promise<void> {
  await expect
    .poll(
      async () => (await desktopDetails(page))?.egress ?? null,
      timeout === undefined ? {} : { timeout },
    )
    .toBe(egress);
}

/** Closes the session shown with its Close button: the app goes home. */
export async function closeSession(page: Page): Promise<void> {
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
}

/** Closes the session shown and waits until its recording is complete: its id. */
export async function closeRecorded(page: Page, state: string, timeout = 10_000): Promise<string> {
  const id = await sessionId(page);
  expect(id).toMatch(/^s-[0-9a-f]{24}$/);
  await closeSession(page);
  await expect
    .poll(
      () => {
        const r = salsaCli(['recording', 'verify', id, '--json'], state);
        return r.status === 0 ? (JSON.parse(r.stdout) as { state: string }).state : r.stderr;
      },
      { timeout },
    )
    .toBe('complete');
  return id;
}

/** The page's clock, as presents' `at`. */
export function now(page: Page): Promise<number> {
  return page.evaluate(() => performance.timeOrigin + performance.now());
}

/** `keys` keys into the xterm (`x`, then Backspace, alternately), each timed from its keydown to
 * the first present after it that isn't a refinement. */
export async function keyLatencies(page: Page, keys: number): Promise<number[]> {
  await clickXterm(page);
  await page.waitForTimeout(300);
  const out: number[] = [];
  for (let i = 0; i < keys; i++) {
    await page.keyboard.press(i % 2 === 0 ? 'x' : 'Backspace');
    const sent = await desktopKeys(page);
    const down = sent.filter((k) => k.down).at(-1);
    expect(down).toBeDefined();
    let echo: { at: number } | undefined;
    await expect
      .poll(
        async () => {
          echo = (await presents(page)).find((p) => p.at > down!.at && !p.refine);
          return echo !== undefined;
        },
        { timeout: 5000, intervals: [5, 10, 20] },
      )
      .toBe(true);
    out.push(echo!.at - down!.at);
    // Let the echo settle before the next key.
    await page.waitForTimeout(50);
  }
  return out;
}

/** The luma PSNR of what the session shows (`which` as `hookOf`'s, or a recording's player)
 * against the X server's screen; -Infinity when their sizes differ, or nothing is shown. */
export async function psnrAgainstXwd(page: Page, v: Vnc, which?: string): Promise<number> {
  const shown = await desktopRgb(page, which);
  const x = xwdRgb(v);
  if (shown === null || shown.width !== x.width || shown.height !== x.height) return -Infinity;
  return lumaPsnr(Buffer.from(shown.rgb, 'base64'), x.rgb);
}

/** Waits until the session's luma PSNR against the X server's screen is at least `db`. */
export async function psnrAtLeast(page: Page, v: Vnc, db: number, timeout = 10_000, which?: string): Promise<void> {
  await expect.poll(() => psnrAgainstXwd(page, v, which), { timeout, intervals: [100, 200, 300, 500] }).toBeGreaterThanOrEqual(db);
}

/** What the page shows of the session's canvas `testid` (`desktop-gl`, `desktop-canvas`), from a
 * screenshot, against the picture the hook reads (`desktopRgb`): whether they are equal, pixel for
 * pixel. */
export async function canvasShowsPicture(page: Page, testid: string): Promise<boolean> {
  const picture = await desktopRgb(page);
  if (picture === null) return false;
  const canvas = desktopElement(page).getByTestId(testid);
  const shown = pngRgb(await canvas.screenshot({ animations: 'disabled', caret: 'initial' }));
  return shown.width === picture.width && shown.height === picture.height && shown.rgb.equals(Buffer.from(picture.rgb, 'base64'));
}

/** The person's preferences, as this page's `preferences_get` answers them, with `changes` over
 * the server's answer (the `--dev` server's one user is every parallel test's, so a test changes
 * its own page's answer, not the user's): `{ keyboard_layout: 'us' }` opens an rdp desktop in
 * physical mode, as the old page's `?keyboard=physical` did. A save in the page's Preferences
 * (`preferences_put`) is kept for this page alone, as the server would keep it: its next read,
 * after a reload too, answers what was saved. */
export async function withPreferences(page: Page, changes: Record<string, unknown>): Promise<void> {
  let saved: { preferences: Record<string, unknown>; etag: string } | null = null;
  let saves = 0;
  await page.route('**/api/v1/me/preferences', async (route) => {
    const method = route.request().method();
    if (method === 'PUT') {
      saves += 1;
      saved = { preferences: route.request().postDataJSON() as Record<string, unknown>, etag: `"page-${saves}"` };
      return route.fulfill({ json: saved, headers: { etag: saved.etag } });
    }
    if (method !== 'GET') return route.fallback();
    if (saved !== null) return route.fulfill({ json: saved, headers: { etag: saved.etag } });
    const response = await route.fetch();
    const body = (await response.json()) as { preferences: Record<string, unknown> };
    await route.fulfill({ response, json: { ...body, preferences: { ...body.preferences, ...changes } } });
  });
}

/** The person's Preferences, in this page: opens them, sets the keyboard layout (`layout`, its
 * value), Cmd as Ctrl (`cmdCtrl`) and Sound in new desktops (`sound`) where given, saves, and
 * waits for Saved. */
export async function savePreferences(
  page: Page,
  set: { layout?: string; cmdCtrl?: 'auto' | 'on' | 'off'; sound?: 'on' | 'muted' },
): Promise<void> {
  await openPreferences(page);
  if (set.layout !== undefined) await page.getByTestId('app-prefs-layout').selectOption(set.layout);
  if (set.cmdCtrl !== undefined) await page.getByTestId(`app-prefs-cmd-ctrl-${set.cmdCtrl}`).check();
  if (set.sound !== undefined) await page.getByTestId(`app-prefs-sound-${set.sound}`).check();
  await page.getByTestId('app-prefs-save').click();
  await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');
}

/** The desktop's clipboard, as the hook counts it. */
export function desktopClipboard(page: Page, which?: string) {
  return hookOf(page, which).desktopClipboard();
}

/** The desktop's keyboard, as the hook reports it. */
export function desktopKeyboard(page: Page, which?: string) {
  return hookOf(page, which).desktopKeyboard();
}

/** The desktop's text field, which has its keyboard, inside the element's shadow root. */
export function desktopInput(page: Page): Locator {
  return desktopElement(page).getByTestId('desktop-input');
}

/** Lets `context`'s pages of the `--dev` server read and write the browser's clipboard: headless
 * Chromium refuses a write without the permission, even in a click. */
export async function grantClipboard(context: BrowserContext): Promise<void> {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: salsaUrl() });
}

/** The session's toasts of `kind` (a notice's kind, `clipboard`, `paste`, `link`, …). */
export function toasts(page: Page, kind: string): Locator {
  return page.locator(`[data-testid="app-toast"][data-kind="${kind}"]:visible`);
}

/** Chooses `item` (`ctrl-alt-del`, `win`, `alt-tab`, `paste`, …) from the shown session's menu. */
export async function choose(page: Page, item: string): Promise<void> {
  await page.locator('[data-testid="app-session-menu"]:visible').click();
  await page.locator(`[data-testid="app-session-menu-${item}"]:visible`).click();
}

/** Double-clicks the word at (`col`, `row`) of the testenv's xterm: xterm selects it, and x11vnc
 * sends a mouse selection at once. The double-click starts a click sequence of its
 * own. */
export async function selectWord(page: Page, v: Vnc, col: number, row: number): Promise<void> {
  const cell = xtermCell(v, col, row);
  const p = await desktopPoint(page, cell.x, cell.y);
  await page.waitForTimeout(XTERM_MULTI_CLICK_MS + 50);
  await page.mouse.dblclick(p.x, p.y);
}

/** Clears the testenv's xterm and echoes each of `words`, each alone at the start of its row from
 * row 0, and waits until the shell has run it (a marker file). */
export async function showWords(page: Page, v: Vnc, words: string[]): Promise<void> {
  const marker = `shown-${randomBytes(4).toString('hex')}`;
  await clickXterm(page);
  await page.keyboard.type(`printf '\\33[H\\33[2J'; ${words.map((w) => `echo ${w}`).join('; ')}; touch ${marker}`);
  await page.keyboard.press('Enter');
  await expect.poll(() => existsSync(path.join(v.dir, marker)), { timeout: 5000 }).toBe(true);
}

/** Whether the two colour patches' centres in what the session shows are within ±6 of the X
 * screen's (desktop-helpers.ts's `patchesOn` opens them). */
export async function patchesMatch(page: Page, v: Vnc, which?: string): Promise<string | true> {
  return patchesMatchRgb(await desktopRgb(page, which), v);
}

/** Opens `target` again from home (where Close left the app), by its link, as a person would, and
 * waits for it to open: the old page's target button. */
export async function reopen(page: Page, target: string): Promise<void> {
  await expect(page.getByTestId('app-home')).toBeVisible();
  await page.getByTestId('salsa-targets-search').fill(target);
  await page.getByTestId(`salsa-target-${target}`).click();
  await sessionOpen(page);
}

/** A free port on 127.0.0.1 that nothing listens on. */
function closedPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as AddressInfo;
      server.close(() => resolve(port));
    });
  });
}

/**
 * A page whose desktop compositor can replay: WebGL2 and the WASM codecs, and WebCodecs'
 * H.264 with `h264`. The old page's desktop had its display worker from the start; in the app a
 * desktop's worker comes with its element, which a target's open makes. So this opens a vnc target
 * of its own that nothing answers: the open fails, and the element keeps its session and worker,
 * drawing nothing. It answers the function that removes the target.
 */
export async function replayPage(page: Page, h264 = false): Promise<() => void> {
  const state = env('SALSA_E2E_STATE');
  const target = uniqueName('vnc-replay');
  addTarget(state, target, await closedPort());
  try {
    await composeDefault(page);
    await page.goto(appUrl(`targets/${target}`));
    await expect(page.getByTestId('app-session-status')).toHaveText('Failed', { timeout: 15_000 });
    await expect
      .poll(() => hookOf(page).desktopMode(), { timeout: 10_000 })
      .toMatchObject(h264 ? { wasm: true, webgl2: true, h264: true } : { wasm: true, webgl2: true });
  } catch (e) {
    removeTarget(state, target);
    throw e;
  }
  return () => removeTarget(state, target);
}

/** The accessible descriptions of the page's nodes named `name`, as Chromium's accessibility tree
 * has them (an element reference across a shadow root, which Playwright's own reading of
 * `aria-describedby` doesn't follow, is the browser's to resolve). */
export async function accessibleDescriptions(page: Page, name: string): Promise<string[]> {
  const cdp = await page.context().newCDPSession(page);
  try {
    const { root } = (await cdp.send('DOM.getDocument', { depth: 0 })) as { root: { backendNodeId: number } };
    const { nodes } = (await cdp.send('Accessibility.queryAXTree', { backendNodeId: root.backendNodeId, accessibleName: name })) as {
      nodes: { description?: { value?: unknown } }[];
    };
    return nodes.map((n) => String(n.description?.value ?? ''));
  } finally {
    await cdp.detach();
  }
}

/** The session's view of its desktop's size and scale. */
export function desktopResize(page: Page, which?: string) {
  return hookOf(page, which).desktopResize();
}

/** The desktop's sound, as the hook reports it. */
export function desktopAudio(page: Page, which?: string) {
  return hookOf(page, which).desktopAudio();
}

/** The Pointers the session sent, as the hook keeps them: each motion (the buttons of the one
 * before, no wheel) went as a datagram over WebTransport, and anything else on the stream;
 * numbered 1, 2, 3, … */
export async function pointersSent(page: Page, which?: string) {
  return (await hookOf(page, which).desktopPointer()).sent;
}

/** The session's desktop's public `details`, which the details panel shows: the old
 * status bar's `display: …` and `audio: …`. Read from the element, not the panel, which would
 * shrink the desktop's box (an rdp desktop follows its box). */
export function desktopDetails(page: Page): Promise<DesktopDetails | null> {
  return desktopElement(page).evaluate((e) => (e as unknown as { details: DesktopDetails | null }).details);
}

/** Waits until the session's details say its display is `width` × `height` at `scale`. */
export async function displayShown(page: Page, width: number, height: number, scale = 100): Promise<void> {
  await expect.poll(async () => (await desktopDetails(page))?.display ?? null).toEqual({ width, height, scale });
}

/** Waits until the session's details say its sound is `sound` (the old bar's `audio: playing`,
 * `audio: muted`, `audio: click to play`, or no item for `none`). */
export async function soundShown(page: Page, sound: DesktopDetails['sound']): Promise<void> {
  await expect.poll(async () => (await desktopDetails(page))?.sound ?? null).toBe(sound);
}

/** The desktop's shown canvas, inside the element's shadow root: the 2D one or the WebGL one,
 * whichever isn't hidden. */
export function shownCanvas(page: Page): Locator {
  return desktopElement(page).locator('[data-testid=desktop-canvas]:not([hidden]), [data-testid=desktop-gl]:not([hidden])');
}

/** The element that is full screen, if one is (through shadow roots: the document's own). */
export function fullScreened(page: Page): Locator {
  return page.locator(':fullscreen');
}

/** Chooses the shown session's zoom in its Session menu: `fit` (Fit to window, how
 * a desktop opens) or `100` (Actual size), and waits until the canvas shows at the factor `shown`
 * gives. */
export async function zoomTo(page: Page, zoom: 'fit' | '100', shown: number): Promise<void> {
  await page.locator('[data-testid="app-session-menu"]:visible').click();
  await page.locator(`[data-testid="app-session-menu-zoom-${zoom}"]:visible`).click();
  await expect.poll(async () => (await desktopResize(page)).shown).toBeCloseTo(shown, 6);
}

/** The shown session's menu's items, by their test ids (`app-session-menu-mute`, …), and closes
 * it again. */
export async function menuItems(page: Page): Promise<string[]> {
  await page.locator('[data-testid="app-session-menu"]:visible').click();
  const list = page.locator('[data-testid="app-session-menu-list"]:visible');
  await expect(list).toBeVisible();
  const ids = await list.locator('[role^="menuitem"]').evaluateAll((items) => items.map((i) => (i as HTMLElement).dataset['testid'] ?? ''));
  await page.keyboard.press('Escape');
  await expect(list).toBeHidden();
  return ids;
}

/** The shown session's menu's Mute item, a checkbox (the menu opened to read it, and closed). */
export async function muteChecked(page: Page): Promise<string | null> {
  await page.locator('[data-testid="app-session-menu"]:visible').click();
  const mute = page.locator('[data-testid="app-session-menu-mute"]:visible');
  await expect(mute).toHaveAttribute('role', 'menuitemcheckbox');
  const checked = await mute.getAttribute('aria-checked');
  await page.keyboard.press('Escape');
  await expect(mute).toBeHidden();
  return checked;
}

/** A click into the shown desktop: the person's gesture that lets its sound start. The
 * old page's was the click on the target's button; in the app a desktop opens at its link, as its
 * page loads, and the browser may hold its sound until a click ("Click the desktop to play"). */
export async function clickToPlay(page: Page): Promise<void> {
  await desktopElement(page).click();
}
