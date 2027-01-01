// Helpers for the app's e2e specs: the app at /app/ on the `--dev`
// server (SALSA_URL) and on the login-mode server with its test IdP (SALSA_LOGIN_URL). What a test
// reads, it reads from the DOM, the elements' public members, the servers' own dev endpoints and
// CLI, and the app's test hook, `window.__salsaAppTest`
// (web/tests/test-hook.ts), which answers for each session element. The app doesn't
// carry it: `withHook(page)` puts it in the page, and `hookOf` and `playerHook` call it.
//
// A test reaches a session's hook with `hookOf(page, which)`: `which` names the session by its
// panel's test id (`app-panel-dev-ssh`, the way to tell two sessions of a workspace apart), its
// element's, or its session id, and with none it is the session shown. Each member is the
// hook's (hook-types.ts), called in the page: `await hookOf(page).terminalText()`. Inside a
// `page.evaluate`, the same is `window.__salsaAppTest.of(which)`, after `await withHook(page)`.

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';

import { type Browser, type BrowserContextOptions, type Locator, type Page, expect } from '@playwright/test';

import type { NetView, SessionEntry, SessionView } from '../test-hook.ts';
import { testHookScript } from '../../scripts/test-hook-script.ts';
import type { SalsaSession } from '../../packages/client/src/session.ts';
import type { SalsaTestHook } from './hook-types.ts';
import { focused, salsaCli } from './desktop-helpers.ts';
import { PROMPT, devGet, loginUrl, salsaUrl } from './helpers.ts';
import { NARROW_FROM, WIDE_FROM } from '../../app/src/nav.ts';

// The test sshd's shell prompt, and the test id of the element with the focus (through open shadow
// roots, the host's).
export { focused } from './desktop-helpers.ts';
export { PROMPT } from './helpers.ts';

/** The app's URL for `path` (relative to /app/) on the server at `base`. */
export function appUrl(path = '', base = salsaUrl()): string {
  return `${base}/app/${path}`;
}

/** Expects the tab's title to be `title`, after the count of what waits for the person,
 * `(N) `, while the banner's Inbox badge shows one: on a shared user
 * another test's confirmation or agent's request may wait. The title and the badge are read
 * together, and the count must be the badge's: a count without the badge, or not the badge's,
 * fails. */
export async function expectTitle(page: Page, title: string): Promise<void> {
  await expect
    .poll(() =>
      page.evaluate(() => {
        const badge = document.querySelector('[data-testid="app-nav-inbox-badge"]')?.textContent ?? '';
        if (badge === '') return document.title;
        const count = `(${badge}) `;
        return document.title.startsWith(count) ? document.title.slice(count.length) : `${document.title} (the badge shows ${badge})`;
      }),
    )
    .toBe(title);
}

/** The element with the focus shows a 2 px ring (`:focus-visible`). */
export async function ringed(page: Page): Promise<void> {
  const ring = await page.evaluate(() => {
    // As focused(): into a shadow root whose focused node has a `salsa-…` test id.
    let e = document.activeElement as HTMLElement;
    for (let inner = e.shadowRoot?.activeElement as HTMLElement | null | undefined; inner?.dataset['testid']?.startsWith('salsa-') === true; inner = e.shadowRoot?.activeElement as HTMLElement | null | undefined) e = inner;
    const s = getComputedStyle(e);
    return { id: (e as HTMLElement).dataset['testid'], style: s.outlineStyle, width: s.outlineWidth };
  });
  expect(ring, `the focus ring of ${ring.id}`).toEqual({ id: ring.id, style: 'solid', width: '2px' });
}

/** Tab (or Shift+Tab) until the control `testId` has the focus, at most `limit` times; it shows its
 * ring. */
export async function tabTo(page: Page, testId: string, back = false, limit = 40): Promise<void> {
  for (let k = 0; k < limit; k += 1) {
    await page.keyboard.press(back ? 'Shift+Tab' : 'Tab');
    if ((await focused(page)) === testId) {
      await ringed(page);
      return;
    }
  }
  throw new Error(`${testId} never took the focus`);
}

/** The view's heading has the focus. */
export async function headingFocused(page: Page): Promise<void> {
  await expect(page.locator('main h1')).toBeFocused();
}

/** Fills the test IdP's password form as `email` (its password is `password`). */
export async function idpSignIn(page: Page, email: string): Promise<void> {
  await page.locator('#login').fill(email);
  await page.locator('#password').fill('password');
  await page.locator('#submit-login').click();
}

/** A new context's page on the login server, signed in to the app as `email` through the IdP,
 * from `path`'s deep link (relative to /app/); it waits for the user's menu. */
export async function appSignedIn(browser: Browser, email: string, path = '', options: BrowserContextOptions = {}): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, ...options });
  const page = await context.newPage();
  await appSignIn(page, email, path);
  return page;
}

/** Signs `page` in to the app on the login server as `email` through the IdP, from `path`'s deep
 * link (relative to /app/); it waits for the user's menu. */
export async function appSignIn(page: Page, email: string, path = ''): Promise<void> {
  await page.goto(appUrl(path, loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page).toHaveURL(appUrl(path, loginUrl()));
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
}

/** Ends the sign-in `page`'s browser holds, as its expiry does: its `expires_at` is now. */
export async function expire(page: Page, state: string): Promise<void> {
  const cookie = (await page.context().cookies()).find((c) => c.name === '__Host-salsa_session');
  expect(cookie).toBeDefined();
  const hash = createHash('sha256').update(cookie!.value).digest('hex');
  execFileSync('python3', [
    '-I',
    '-c',
    `import sqlite3, sys, time
db = sqlite3.connect(sys.argv[1], timeout=10)
n = db.execute("UPDATE login_sessions SET expires_at = ? WHERE token_sha256 = ?", (int(time.time()) - 1, bytes.fromhex(sys.argv[2]))).rowcount
db.commit()
sys.exit(0 if n == 1 else 1)`,
    path.join(state, 'salsa.db'),
    hash,
  ]);
}

/** Signs the page out from the user's menu: the app is at sign-in. */
export async function appSignOut(page: Page): Promise<void> {
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-sign-out').click();
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await expect(page.getByTestId('app-user-menu')).toHaveCount(0);
}

/** The target names home lists, in order, once its list (or its empty state) has loaded. */
export async function homeTargets(page: Page): Promise<string[]> {
  await expect(page.getByTestId('salsa-targets-list').or(page.getByTestId('salsa-targets-empty'))).toBeVisible();
  if ((await page.getByTestId('salsa-targets-list').count()) === 0) return [];
  return page.getByTestId('salsa-targets-list').locator('a[data-testid^="salsa-target-"]').evaluateAll((links) =>
    links.map((a) => (a as HTMLElement).dataset['testid']!.slice('salsa-target-'.length)),
  );
}

/** The session element's public status. */
export function elementStatus(page: Page, testId = 'app-session-terminal'): Promise<{
  status: string;
  session: string | null;
  role: string | null;
  error: string | null;
}> {
  return page.getByTestId(testId).evaluate((e) => (e as unknown as { status: never }).status);
}

/** Waits for the session view's status to read Open. */
export async function sessionOpen(page: Page, timeout = 15_000): Promise<void> {
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout });
}

/** The `--dev` server's screen of the terminal session the view shows (its dev snapshot). */
export async function gatewayLines(page: Page): Promise<string[]> {
  const { session } = await elementStatus(page);
  if (session === null) return [];
  const response = await devGet(page, session, 'snapshot');
  if (!response.ok()) return [];
  return ((await response.json()) as { lines: string[] }).lines;
}

/** Waits until the `--dev` server's screen of the view's terminal holds `text`. */
export async function gatewayShows(page: Page, text: string, timeout = 10_000): Promise<void> {
  await expect.poll(async () => (await gatewayLines(page)).join('\n'), { timeout }).toContain(text);
}

/** Whether the audit in `state` has `action` for `subject`. */
export function audited(state: string, action: string, subject: string): boolean {
  const r = salsaCli(['audit', 'list', '--json', '--limit', '0'], state);
  const entries = (JSON.parse(r.stdout) as { entries: { action: string; subject: string }[] }).entries;
  return entries.some((x) => x.action === action && x.subject === subject);
}

/** The audit in `state`, every entry, oldest first. */
export function auditEntries(state: string): { actor: string; action: string; subject: string; detail: unknown }[] {
  const r = salsaCli(['audit', 'list', '--json', '--limit', '0'], state);
  return (JSON.parse(r.stdout) as { entries: { actor: string; action: string; subject: string; detail: unknown }[] }).entries;
}

/** The signed-in caller's `me`, read from the page (its cookie). */
export async function meOf(page: Page): Promise<{ id: string; kind: string; email: string | null; name: string | null; method: string; admin: boolean }> {
  return page.evaluate(async () => (await (await fetch('/api/v1/me', { credentials: 'same-origin' })).json()) as never);
}

/** A desktop element's shown screen as the element maps the pointer through it (pointer.ts's
 * `surfacePoint`): its visible screen canvas's box over the desktop's public `size`. Null until
 * the canvas shows the desktop: `size` comes with the surface, and the box takes the surface's
 * size at the first present after it. Not the canvas's own `width`: that is the placeholder of
 * the display worker's OffscreenCanvas, which takes a frame's size only once the worker commits
 * it, and read before that (300) it put a click 3.4 times too far.
 * Self-contained: it runs in the page. */
function shownScreen(e: Element): { left: number; top: number; sx: number; sy: number } | null {
  const size = (e as unknown as { size: { width: number; height: number } | null }).size;
  const c = [...e.shadowRoot!.querySelectorAll<HTMLCanvasElement>('canvas[part="screen"]')].find((c) => !c.hidden);
  if (size === null || c === undefined || c.style.width === '') return null;
  const r = c.getBoundingClientRect();
  return { left: r.left, top: r.top, sx: r.width / size.width, sy: r.height / size.height };
}

/** `element`'s shown screen (`shownScreen`), once it shows. */
async function shownScreenOf(element: Locator, timeout = 10_000): Promise<NonNullable<ReturnType<typeof shownScreen>>> {
  let box: ReturnType<typeof shownScreen> = null;
  await expect.poll(async () => (box = await element.evaluate(shownScreen)) !== null, { timeout }).toBe(true);
  return box!;
}

/** Where desktop pixel (x, y) of `element`'s desktop is on the page, once it shows. */
async function screenPoint(element: Locator, x: number, y: number): Promise<{ x: number; y: number }> {
  const b = await shownScreenOf(element);
  return { x: b.left + (x + 0.5) * b.sx, y: b.top + (y + 0.5) * b.sy };
}

/** Where desktop pixel (x, y) of the view's desktop is on the page, once it shows. */
export function desktopPoint(page: Page, x: number, y: number): Promise<{ x: number; y: number }> {
  return screenPoint(page.getByTestId('app-session-desktop'), x, y);
}

export type Theme = 'light' | 'dark';

/** Sets the kept theme before the app's script runs, for every page of the context. */
export async function withTheme(page: Page, theme: Theme): Promise<void> {
  await page.addInitScript((t) => localStorage.setItem('salsa.theme', t), theme);
}

/** A page of a new `bypassCSP` context with `theme` kept. */
export async function themed(browser: Browser, theme: Theme): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP: true });
  const page = await context.newPage();
  await withTheme(page, theme);
  return page;
}

/** No route scrolls sideways (the narrow window). The app's shell is measured
 * once it has the layout its window's width gives it (nav.ts): it changes layout on a media query's
 * change, which the browser tells it at its next frame, after a `setViewportSize` has returned (the
 * shell still `wide` at 375 px scrolled the page by 13 px). */
export async function noSidewaysScroll(page: Page): Promise<void> {
  const shell = page.getByTestId('app-shell');
  if ((await shell.count()) > 0) {
    await expect
      .poll(
        () =>
          shell.evaluate(
            (s, { wide, narrow }) => {
              const layout = s.getAttribute('data-layout');
              const from = (px: number) => matchMedia(`(min-width: ${px}px)`).matches;
              return layout === 'bare' || layout === (from(wide) ? 'wide' : from(narrow) ? 'narrow' : 'phone');
            },
            { wide: WIDE_FROM, narrow: NARROW_FROM },
          ),
        { message: `${page.url()}: the shell has its window's layout` },
      )
      .toBe(true);
  }
  const { scroll, inner } =await page.evaluate(() => ({ scroll: document.documentElement.scrollWidth, inner: innerWidth }));
  expect(scroll, `${page.url()} scrolls sideways`).toBeLessThanOrEqual(inner);
}

/** Opens the row menu `menu` and checks that each of `items` is whole: inside the window, and what
 * is at its middle (no box around its button, a table's region, clips it); then closes it, the
 * focus back on its button. */
export async function menuWhole(page: Page, menu: string, items: readonly string[], where: string): Promise<void> {
  await page.getByTestId(menu).click();
  for (const id of items) {
    const item = page.getByTestId(id);
    await expect(item, `${where}: ${id}`).toBeVisible();
    const seen = await item.evaluate((el) => {
      const box = el.getBoundingClientRect();
      const at = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
      return {
        inside: box.top >= 0 && box.left >= 0 && box.bottom <= document.documentElement.clientHeight && box.right <= document.documentElement.clientWidth,
        atItsMiddle: at !== null && el.contains(at),
      };
    });
    expect(seen, `${where}: ${id} whole`).toEqual({ inside: true, atItsMiddle: true });
  }
  await page.keyboard.press('Escape');
  await expect(page.getByTestId(menu)).toBeFocused();
}

/** One focus change on a page `recordFocus` watches. */
type FocusEntry = { t: number; focus?: string; focusin?: string; focusout?: string; key?: string; stack?: string; ready?: string; selected?: string; window?: string };

/**
 * Records where the focus goes on `page` from its first document on: each `focus()` call (with
 * the stack that made it), each `focusin` and `focusout` (through shadow roots), each key, the
 * window's own `focus` and `blur`, each session element's `salsa-ready`, and each tab that becomes
 * selected (`aria-selected`). `focusLog` reads it back. A keyboard walk whose focus moves with no
 * key to move it can fail rarely, and only in a whole suite. The log, attached when such a walk fails, says what moved the
 * focus. `focus()` is wrapped, and still does what it did.
 */
export async function recordFocus(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const log: FocusEntry[] = [];
    (window as unknown as { __salsaFocusLog: FocusEntry[] }).__salsaFocusLog = log;
    const now = () => Math.round(performance.now());
    const name = (el: EventTarget | null) =>
      el instanceof HTMLElement ? (el.dataset['testid'] ?? `${el.tagName.toLowerCase()}.${el.className}`) : String(el);
    const focus = HTMLElement.prototype.focus;
    HTMLElement.prototype.focus = function (this: HTMLElement, options?: FocusOptions) {
      log.push({ t: now(), focus: name(this), stack: new Error().stack?.split('\n').slice(2, 10).join(' | ') ?? '' });
      focus.call(this, options);
    };
    document.addEventListener('focusin', (e) => log.push({ t: now(), focusin: name(e.composedPath()[0] ?? null) }), true);
    document.addEventListener('focusout', (e) => log.push({ t: now(), focusout: name(e.composedPath()[0] ?? null) }), true);
    document.addEventListener('keydown', (e) => log.push({ t: now(), key: e.key }), true);
    document.addEventListener('salsa-ready', (e) => log.push({ t: now(), ready: name(e.target) }), true);
    window.addEventListener('focus', (e) => e.target === window && log.push({ t: now(), window: 'focus' }));
    window.addEventListener('blur', (e) => e.target === window && log.push({ t: now(), window: 'blur' }));
    new MutationObserver((changes) => {
      for (const c of changes) {
        if (c.target instanceof HTMLElement && c.target.getAttribute('aria-selected') === 'true') log.push({ t: now(), selected: name(c.target) });
      }
    }).observe(document, { subtree: true, attributes: true, attributeFilter: ['aria-selected'] });
  });
}

/** What `recordFocus` recorded on `page`, and where the focus is now. */
export async function focusLog(page: Page): Promise<string> {
  const entries = await page
    .evaluate(() => {
      const name = (el: Element | null) => (el instanceof HTMLElement ? (el.dataset['testid'] ?? `${el.tagName.toLowerCase()}.${el.className}`) : String(el));
      let deep = document.activeElement;
      while (deep?.shadowRoot?.activeElement) deep = deep.shadowRoot.activeElement;
      const now = `now: ${name(document.activeElement)}, deep: ${name(deep)}, the document ${document.hasFocus() ? 'has' : "hasn't"} the focus`;
      return [...((window as unknown as { __salsaFocusLog?: FocusEntry[] }).__salsaFocusLog ?? []), { t: Math.round(performance.now()), focus: now }];
    })
    .catch((e: unknown) => [{ t: -1, focus: `no log: ${String(e)}` }]);
  return entries.map((e) => JSON.stringify(e)).join('\n');
}

/** Each of `items` (test ids) lies wholly inside the window: an open menu is never drawn past an
 * edge of it. */
export async function insideWindow(page: Page, items: readonly string[]): Promise<void> {
  const width = await page.evaluate(() => document.documentElement.clientWidth);
  for (const id of items) {
    const box = await page.getByTestId(id).boundingBox();
    expect(box, `${id} has no box`).not.toBeNull();
    expect(box!.x, `${id} starts left of the window`).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width, `${id} ends right of the window`).toBeLessThanOrEqual(width);
  }
}

/**
 * The WAI-ARIA APG menu button's keys on `button`, whose menu holds
 * `items` (test ids, in order). It starts with the focus on the button and the menu closed, and
 * ends the same way.
 */
export async function menuKeys(page: Page, button: Locator, items: readonly string[]): Promise<void> {
  const list = page.locator(`#${await button.getAttribute('aria-controls')}`);
  const item = (i: number) => page.getByTestId(items[i]!);
  const last = items.length - 1;
  await expect(button).toBeFocused();
  await expect(button).toHaveAttribute('aria-haspopup', 'menu');
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(list).toHaveAttribute('role', 'menu');
  await expect(list).toBeHidden();
  // Enter opens on the first item; ArrowDown and ArrowUp move, wrapping; Home and End.
  await page.keyboard.press('Enter');
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  await expect(list).toBeVisible();
  await expect(item(0)).toBeFocused();
  await insideWindow(page, items);
  for (let i = 1; i <= last; i += 1) {
    await page.keyboard.press('ArrowDown');
    await expect(item(i)).toBeFocused();
  }
  await page.keyboard.press('ArrowDown');
  await expect(item(0)).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(item(last)).toBeFocused();
  await page.keyboard.press('Home');
  await expect(item(0)).toBeFocused();
  await page.keyboard.press('End');
  await expect(item(last)).toBeFocused();
  // The roving tabindex: only the active item is in the tab order.
  for (let i = 0; i <= last; i += 1) await expect(item(i)).toHaveAttribute('tabindex', i === last ? '0' : '-1');
  // Escape closes, the focus back on the button.
  await page.keyboard.press('Escape');
  await expect(list).toBeHidden();
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(button).toBeFocused();
  // ArrowUp opens on the last; ArrowDown on the first; Space too.
  await page.keyboard.press('ArrowUp');
  await expect(item(last)).toBeFocused();
  await page.keyboard.press('Escape');
  await page.keyboard.press('ArrowDown');
  await expect(item(0)).toBeFocused();
  await page.keyboard.press('Escape');
  await page.keyboard.press(' ');
  await expect(item(0)).toBeFocused();
  // Tab closes it and moves on.
  await page.keyboard.press('Tab');
  await expect(list).toBeHidden();
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(button).not.toBeFocused();
  await expect(item(0)).not.toBeFocused();
  // A click outside closes it.
  await button.focus();
  await page.keyboard.press('Enter');
  await expect(list).toBeVisible();
  await page.mouse.click(2, 300);
  await expect(list).toBeHidden();
  await button.focus();
}

const require = createRequire(import.meta.url);
let axe: string | undefined;

/** axe-core's script, for a page of a `bypassCSP` context (read once). */
export function axeSource(): string {
  axe ??= readFileSync(require.resolve('axe-core/axe.min.js'), 'utf8');
  return axe;
}

/** The WCAG 2.2 AA rules as the gate tests them, and best practice. */
export const AXE_TAGS = ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'];

/** axe's violations on the page now, as `rule: target…` lines: the page with its frames, as a
 * person meets them. axe is added to each frame, which answers the top's from any origin (a frame
 * without it would hold the run up for a minute), so a frame's content counts as the landmark that
 * holds the frame, and the page-level rules (a `main`, an `h1`) are the top document's alone. A
 * page under a CSP needs `bypassCSP`. */
export async function axeViolations(page: Page): Promise<string[]> {
  for (const frame of page.frames()) {
    if (!(await frame.evaluate(() => 'axe' in window))) await frame.addScriptTag({ content: axeSource() });
    await frame.evaluate(() => (window as unknown as { axe: { configure: (c: object) => void } }).axe.configure({ allowedOrigins: ['<unsafe_all_origins>'] }));
  }
  const found = await page.evaluate(async (tags) => {
    // A colour on its way from one state's to the next's (a button that has just become the
    // page's main one, 140 ms) is neither's: axe reads the page once its transitions have ended.
    // Those alone: a skeleton's or a spinner's animation never ends.
    await Promise.all(
      document
        .getAnimations()
        .filter((a) => a instanceof CSSTransition)
        .map((a) => a.finished.catch(() => undefined)),
    );
    const axe = (window as unknown as { axe: { run: (c: Document, o: object) => Promise<{ violations: { id: string; nodes: { target: unknown[]; failureSummary?: string }[] }[] }> } }).axe;
    const result = await axe.run(document, { runOnly: { type: 'tag', values: tags }, resultTypes: ['violations'] });
    return result.violations.flatMap((v) => v.nodes.map((n) => `${v.id}: ${JSON.stringify(n.target)} ${n.failureSummary ?? ''}`));
  }, AXE_TAGS);
  return found;
}

/** The page's controls (links, buttons, fields, a details' summary, anything else focusable)
 * that have no `data-testid` (design/validation.md §7, "stable test IDs"), outside the elements'
 * shadow roots, which are the elements' own: each as its tag and its text or name. */
export function withoutTestId(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const controls = 'a[href], button, input, select, textarea, summary, [tabindex]:not([tabindex="-1"])';
    return [...document.querySelectorAll<HTMLElement>(controls)]
      .filter((e) => e.dataset['testid'] === undefined && e.getClientRects().length > 0)
      .map((e) => `${e.tagName.toLowerCase()} "${(e.getAttribute('aria-label') ?? e.textContent ?? '').trim().slice(0, 40)}"`);
  });
}

// -- The workspace -------------------------------------------------------------------------------

/** A workspace tab's panel: `app-panel-NAME`, or `app-panel-join.ID`. Tests with more than one tab
 * locate inside a panel, since each holds its own element and controls. */
export function panel(page: Page, name: string): Locator {
  return page.getByTestId(`app-panel-${name}`);
}

/** Opens target `name` from home, in place (the workspace keeps its other tabs): Targets in the
 * banner, the search, then the target's link. */
export async function openFromHome(page: Page, name: string): Promise<void> {
  await page.getByTestId('app-nav-targets').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await page.getByTestId('salsa-targets-search').fill(name);
  await page.getByTestId(`salsa-target-${name}`).click();
  await expect(page.getByTestId('app-session-target')).toHaveText(name);
}

/** Opens the person's Preferences from the user's menu, and waits until they have loaded. */
export async function openPreferences(page: Page): Promise<void> {
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-preferences').click();
  await expect(page.getByTestId('app-preferences')).toBeVisible();
  await expect(page.getByTestId('app-prefs-form')).toBeVisible();
}

/** Waits for a panel's status to read Open. */
export async function panelOpen(p: Locator, timeout = 15_000): Promise<void> {
  await expect(p.getByTestId('app-session-status')).toHaveText('Open', { timeout });
}

/** The element of a panel: its terminal or its desktop. */
export function panelElement(p: Locator): Locator {
  return p.locator('salsa-terminal, salsa-desktop');
}

/** A panel's element's public status. */
export function panelStatus(p: Locator): Promise<{
  status: string;
  session: string | null;
  role: string | null;
  error: string | null;
  exitStatus: number | null;
  exitSignal: string | null;
}> {
  return panelElement(p).evaluate((e) => (e as unknown as { status: never }).status);
}

/** Where desktop pixel (x, y) of a panel's desktop is on the page, once it shows. */
export function panelPoint(p: Locator, x: number, y: number): Promise<{ x: number; y: number }> {
  return screenPoint(p.getByTestId('app-session-desktop'), x, y);
}

/** The `--dev` server's dev stats of session `id` (`video.primary.visibility` among them). */
export async function sessionStats(page: Page, id: string): Promise<Record<string, any>> {
  const response = await devGet(page, id, 'stats');
  expect(response.ok()).toBe(true);
  return (await response.json()) as Record<string, any>;
}

/** The `--dev` server's screen of terminal session `id`. */
export async function sessionLines(page: Page, id: string): Promise<string> {
  const response = await devGet(page, id, 'snapshot');
  if (!response.ok()) return '';
  return ((await response.json()) as { lines: string[] }).lines.join('\n');
}

/** Drops a panel's connection, the net worker's `drop`: a test-only reach
 * through the element's public `session` to its link, since the app has no test hook. */
export async function dropConnection(p: Locator): Promise<void> {
  await panelElement(p).evaluate((e) => {
    const link = (e as unknown as { session: { link: { post: (m: object) => void } } }).session.link;
    link.post({ type: 'drop', fresh: false });
  });
}

/** What the shown session's proof-of-possession key is: its kind, and whether it can
 * be exported, never the key. A test-only reach through the element's public `session` (the
 * library's `@internal` `popKeyView()`): the hook gives out nothing of the key. Null before the
 * session's first open or join. */
export function popKeyOf(page: Page): ReturnType<SalsaSession<unknown>['popKeyView']> {
  return page.locator('salsa-terminal:not([hidden]), salsa-desktop:not([hidden])').evaluate((e) =>
    (e as unknown as { session: { popKeyView(): Promise<never> } }).session.popKeyView(),
  );
}

/** Waits until a panel's desktop has presented its first picture: its screen canvas's box has
 * the desktop's size (`shownScreen`; the public `size` alone comes before the first present), so
 * that a point of it is where the picture is. */
export async function panelDrawn(p: Locator, timeout = 10_000): Promise<void> {
  await shownScreenOf(p.getByTestId('app-session-desktop'), timeout);
}

// -- The app's test hook ------------------------------------------------------------------------

/** One session's hook in the app: `SalsaTestHook`'s members, less a recording's player's, with
 * the connection and the session. */
export interface SessionTestHook extends Omit<SalsaTestHook, 'playerText' | 'playerPosition' | 'desktopPlayer'> {
  kind(): 'terminal' | 'desktop';
  /** The connection, null before the session's first. */
  net(): NetView | null;
  /** The session's attachment, null before the first. */
  state(): SessionView | null;
}

/** A recording player's hook in the app: the player's members,
 * and what the desktop members read of a desktop's recording, from the desktop session the
 * `<salsa-player>` draws it with (a terminal's recording has none, and those throw). */
export interface PlayerTestHook
  extends Pick<SalsaTestHook, 'playerText' | 'playerPosition' | 'desktopPlayer' | 'desktopSnapshot' | 'desktopRgb' | 'desktopStats' | 'desktopAudio' | 'setVisibility' | 'selection'> {
  kind(): 'player';
}

/** `window.__salsaAppTest`. */
export interface AppTestHook {
  /** The session elements in the document, in its order. */
  sessions(): SessionEntry[];
  /** The hook of one session, or of a `<salsa-player>` (`which` the element, or its test id);
   * throws when no element is that one. */
  of(which?: Element | string): SessionTestHook;
}

declare global {
  interface Window {
    readonly __salsaAppTest: AppTestHook;
  }
}

/** A hook, as the test sees it: each member, called in the page, answers a promise. */
export type Remote<H> = {
  readonly [K in keyof H]: H[K] extends (...args: infer A) => infer R ? (...args: A) => Promise<Awaited<R>> : never;
};

/** A session's hook, as the test sees it. */
export type RemoteHook = Remote<SessionTestHook>;

/** The hook of the session `which` names on `page` (a panel's or an element's test id, or a
 * session id), or of the one shown. */
export function hookOf(page: Page, which?: string): RemoteHook {
  return remoteHook<SessionTestHook>(page, which);
}

/** The hook of the recording player on `page` (a recording's page: `app-player-element`). */
export function playerHook(page: Page, which = 'app-player-element'): Remote<PlayerTestHook> {
  return remoteHook<PlayerTestHook>(page, which);
}

/** The pages the hook is put in from each document's start. */
const hooked = new WeakSet<Page>();

/** Puts the app's test hook (`window.__salsaAppTest`, web/tests/test-hook.ts) in `page`: in each
 * document it loads from now on, from the document's start, and in the one it shows (where it
 * keeps the notices of the sessions open from now). Again does nothing. Called before the page's
 * first `goto`, its sessions' notices are kept from their first status. */
export async function withHook(page: Page): Promise<void> {
  if (!hooked.has(page)) {
    hooked.add(page);
    await page.addInitScript(testHookScript());
  }
  await page.evaluate(testHookScript());
}

function remoteHook<H>(page: Page, which: string | undefined): Remote<H> {
  return new Proxy({} as Remote<H>, {
    get: (_, member) => {
      if (typeof member !== 'string') return undefined;
      // [whether the page has the hook, the member's answer]: without it, it is put in, once.
      const call = (args: unknown[]): Promise<readonly [boolean, unknown]> =>
        page.evaluate(
          async ([m, a, w]): Promise<readonly [boolean, unknown]> => {
            if (!('__salsaAppTest' in window)) return [false, undefined];
            const hook = window.__salsaAppTest.of(w ?? undefined) as unknown as Record<string, (...x: unknown[]) => unknown>;
            const f = hook[m as string];
            if (typeof f !== 'function') throw new Error(`the hook has no ${String(m)}`);
            return [true, await f(...(a as unknown[]))];
          },
          [member, args, which ?? null] as const,
        );
      return async (...args: unknown[]) => {
        let [has, answer] = await call(args);
        if (!has) {
          await withHook(page);
          [has, answer] = await call(args);
        }
        return answer;
      };
    },
  });
}

/** The visible rows of the session's terminal (`which` as `hookOf`'s), joined with `\n`. */
export function screenText(page: Page, which?: string): Promise<string> {
  return hookOf(page, which).terminalText();
}

/** Opens target `name` on the `--dev` server's app at the session view, with the page's `query`
 * (`?dev_latency_ms=100`, `?transport=wss`), and waits for its status to read Open. */
export async function openTarget(page: Page, name: string, query = '', base = salsaUrl()): Promise<void> {
  await page.goto(appUrl(`targets/${encodeURIComponent(name)}${query}`, base));
  await sessionOpen(page);
}

/** Waits until the shown terminal has the keyboard and its shell's prompt on its screen: what a
 * person waits for before typing. Its status reads Open a moment before its first picture, and
 * the keyboard moves into it at that picture (the element's `ready`): keys typed in between go
 * to the page's heading, and are lost. */
export async function terminalReady(page: Page): Promise<void> {
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await expect.poll(() => screenText(page)).toContain(PROMPT);
}

/** Opens dev-ssh in the app (as `openTarget`), and waits for the shell's prompt on its screen. */
export async function openAppShell(page: Page, query = '', base = salsaUrl()): Promise<void> {
  await openTarget(page, 'dev-ssh', query, base);
  await expect.poll(() => screenText(page)).toContain(PROMPT);
}

/** Types a command line into the shown terminal and presses Enter. */
export async function typeLine(page: Page, command: string): Promise<void> {
  await page.locator('[data-testid="app-session-terminal"]:not([hidden])').click();
  await page.keyboard.type(command);
  await page.keyboard.press('Enter');
}

/** The app's join link of the session `id`, a terminal's, on the server at `base`. */
export function joinUrl(id: string, query = '', base = salsaUrl()): string {
  return appUrl(`sessions/${encodeURIComponent(id)}?kind=terminal${query}`, base);
}

/** The join link the shown session's menu copies (its toast shows it, copied or not), as a URL. */
export async function copiedJoinLink(page: Page): Promise<string> {
  // Each copy adds a toast: this one's is the newest.
  const toasts = page.locator('[data-testid="app-toast"][data-kind="link"]');
  const before = await toasts.count();
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-copy-link').click();
  await expect(toasts).toHaveCount(before + 1);
  const toast = toasts.last();
  const link = /https:\/\/\S+\/app\/sessions\/\S+\?kind=(?:terminal|desktop)/.exec((await toast.textContent()) ?? '')?.[0];
  if (link === undefined) throw new Error(`no join link in ${await toast.textContent()}`);
  return link;
}

/** The shown session's typeahead (the hook's). */
export function typeahead(page: Page) {
  return hookOf(page).typeahead();
}

/** The shown session's T3 key timings. */
export async function t3Keys(page: Page) {
  return (await hookOf(page).t3()).keys;
}

/** Waits until typeahead's SRTT is above `ms`. */
export async function srttAbove(page: Page, ms: number): Promise<void> {
  await expect.poll(async () => (await typeahead(page)).srtt_ms ?? 0).toBeGreaterThan(ms);
}

/** Waits until typeahead isn't waiting for an ack. */
export async function notWaiting(page: Page): Promise<void> {
  await expect.poll(async () => (await typeahead(page)).waiting).toBe(false);
}

/** Types `key` once typeahead isn't waiting, and waits for its prediction to be confirmed. */
export async function confirmFirst(page: Page, key: string): Promise<number> {
  await notWaiting(page);
  const before = (await typeahead(page)).stats.confirmed;
  await page.keyboard.type(key);
  await expect
    .poll(async () => {
      const t = await typeahead(page);
      return t.stats.confirmed > before && t.predictions.length === 0;
    })
    .toBe(true);
  return before;
}

/** The page's clock, as the hook's times are (`performance.timeOrigin + performance.now()`). */
export function pageNow(page: Page): Promise<number> {
  return page.evaluate(() => performance.timeOrigin + performance.now());
}

/** Closes the session shown with its Close button: the app goes home. */
export async function closeShown(page: Page): Promise<void> {
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.locator('salsa-terminal, salsa-desktop')).toHaveCount(0);
}

/** The first present of the shown desktop at or after `since`, read in the page; undefined before
 * there is one (or a hook, or a desktop). */
async function firstPresent(page: Page, since: number): Promise<number | undefined> {
  await withHook(page);
  return page.evaluate((since) => {
    try {
      return window.__salsaAppTest.of().desktopPresents().find((p) => p.at >= since)?.at;
    } catch {
      return undefined;
    }
  }, since);
}

/** Opens the desktop `target` from home by its link, as a person would (home's search finds it
 * first, among the tests' own targets): the time from the click to the first present. */
export async function timedDesktopOpen(page: Page, target: string): Promise<number> {
  await page.getByTestId('salsa-targets-search').fill(target);
  const link = page.getByTestId(`salsa-target-${target}`);
  await expect(link).toBeVisible();
  const clicked = await pageNow(page);
  await link.click();
  let first: number | undefined;
  await expect
    .poll(
      async () => {
        first = await firstPresent(page, clicked);
        return first !== undefined;
      },
      { timeout: 10_000 },
    )
    .toBe(true);
  await sessionOpen(page);
  return first! - clicked;
}

/** Chooses `name` in the target picker `testId` (runs/target-picker.tsx: the task box's Target):
 * typed, then its option clicked, as a person searching their targets does. */
export async function chooseTarget(scope: Page | Locator, testId: string, name: string): Promise<void> {
  const field = scope.getByTestId(testId);
  await field.fill(name);
  await scope.locator(`[data-testid="${testId}-option"][data-value="${name}"]`).click();
  await expect(field).toHaveValue(name);
}

/** Adds `name` to the targets picker `testId` (Also on, a token's Targets): typed in its field,
 * then its option clicked; it is listed among those chosen. */
export async function addTarget(scope: Page | Locator, testId: string, name: string): Promise<void> {
  const field = scope.getByTestId(`${testId}-field`);
  await field.fill(name);
  await scope.locator(`[data-testid="${testId}-field-option"][data-value="${name}"]`).click();
  await expect(scope.locator(`[data-testid="${testId}-chosen-target"][data-value="${name}"]`)).toBeVisible();
  await expect(field).toHaveValue('');
}

/** Expects the target picker `testId` to offer `names` (in any order: the person's recent ones
 * come first) with nothing more typed: opened by Down, as a person opens it, then closed by Escape,
 * with the focus left in its field. */
export async function expectTargetOptions(scope: Page | Locator, testId: string, names: readonly string[]): Promise<void> {
  const field = scope.getByTestId(testId);
  await field.focus();
  if ((await field.getAttribute('aria-expanded')) !== 'true') await field.press('ArrowDown');
  const options = scope.locator(`[data-testid="${testId}-option"]`);
  await expect.poll(async () => (await options.evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset['value'] ?? ''))).sort()).toEqual([...names].sort());
  await field.press('Escape');
  await expect(field).toHaveAttribute('aria-expanded', 'false');
}
