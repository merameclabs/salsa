import { type Page, expect, test } from '@playwright/test';

import { hookOf } from './app-helpers.ts';
import { desktopElement, desktopInput, desktopKeys, desktopPoint, desktopStats, openDesktop, pointersSent } from './desktop-app-helpers.ts';
import { type Desktop, type Vnc, desktopFor, env, pngRgb, pointerAt, rdpDesktopFor, x11, xwdRgb } from './desktop-helpers.ts';

// The drawn cursor and pointer lock (design/display-and-media.md §9). A cursor shape CSS can't
// show (over 32 CSS px, or one whose pixels invert what is under them, an XOR cursor's) is drawn
// over the desktop where the pointer is, its inverting pixels inverting the desktop's. In the
// full screen the session menu's "Full screen with the mouse locked" enters, a click on the
// desktop locks the pointer: the drawn cursor follows its motion, an rdp host that takes relative
// input gets that motion (the testenv's shadow server, `+mouse-relative`, as Windows 11 does), and
// a vnc desktop the drawn cursor's positions. Leaving full screen, or Escape, unlocks it.

// The 1024 × 768 desktop whole in the viewport, at one CSS pixel a desktop pixel.
test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

/** Escape's keysym. */
const ESCAPE = 0xff1b;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

function cursorState(page: Page) {
  return hookOf(page).desktopCursor();
}

/** Moves the page's pointer to the desktop's (x, y), and waits until the X server's pointer is
 * there and the host's cursor shape for it has come and stayed: the host sends a shape whenever its
 * own changes under the pointer, which would replace one the test shows. */
async function moveAndSettle(page: Page, v: Vnc, x: number, y: number): Promise<void> {
  const at = await desktopPoint(page, x, y);
  await page.mouse.move(at.x, at.y);
  await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x, y });
  let last = '';
  await expect
    .poll(
      async () => {
        const now = JSON.stringify((await desktopStats(page)).cursor);
        const same = now === last;
        last = now;
        return same;
      },
      { intervals: [500] },
    )
    .toBe(true);
}

/** Where the page draws the locked pointer's cursor once it has stayed put for 250 ms. Headless
 * Chromium follows a lock with a move of its own, back towards the window's corner, which a real
 * mouse doesn't make; when it comes before the lock, as unlocked motion, the edge may drop it as
 * older than the click's release (a datagram never overtakes a button), so the host's pointer and
 * the drawn cursor need not agree here. */
async function settledDrawn(page: Page): Promise<{ x: number; y: number }> {
  let last = '';
  await expect
    .poll(
      async () => {
        const state = await cursorState(page);
        const now = JSON.stringify(state.drawn);
        const same = state.locked && state.drawn !== null && now === last;
        last = now;
        return same;
      },
      { intervals: [250] },
    )
    .toBe(true);
  return JSON.parse(last) as { x: number; y: number };
}

/** A shape of `w` × `h`, every pixel `rgba`, its hot spot at (hx, hy), as channel 4 gives it. */
async function setShape(page: Page, w: number, h: number, hx: number, hy: number, rgba: number[]): Promise<void> {
  const pixels = Array.from({ length: w * h }, () => rgba).flat();
  await hookOf(page).setDesktopCursor({ width: w, height: h, hot_x: hx, hot_y: hy, pixels });
}

/** The page's pixels in the desktop's rectangle (x, y, w, h), as the screen shows them. */
async function shown(page: Page, x: number, y: number, w: number, h: number): Promise<Buffer> {
  const at = await desktopPoint(page, x, y);
  const png = await page.screenshot({ clip: { x: at.x - 0.5, y: at.y - 0.5, width: w, height: h } });
  const { width, rgb } = pngRgb(png);
  expect(width).toBe(w);
  return rgb;
}

/** The X server's pixels in the rectangle (x, y, w, h). */
function served(v: Vnc, x: number, y: number, w: number, h: number): Buffer {
  const screen = xwdRgb(v);
  const out = Buffer.alloc(w * h * 3);
  for (let row = 0; row < h; row++) screen.rgb.copy(out, row * w * 3, ((y + row) * screen.width + x) * 3, ((y + row) * screen.width + x + w) * 3);
  return out;
}

test('a cursor over 32 CSS pixels is drawn over the desktop where the pointer is', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target, 'rects');
  // Over the root window, right of and below the xterm, where the host's own shape stays one.
  await moveAndSettle(page, desktop.vnc, 850, 650);
  // A 48 × 48 red shape, its hot spot at (4, 4): Chrome won't show it as a CSS cursor near its UI.
  await setShape(page, 48, 48, 4, 4, [255, 0, 0, 255]);
  await expect.poll(() => cursorState(page)).toEqual({ drawn: { x: 850, y: 650 }, locked: false, css: 'none' });
  // Drawn with its hot spot on the pointer: red from (846, 646), 48 pixels on.
  const box = (await page.getByTestId('drawn-cursor').boundingBox())!;
  const origin = await desktopPoint(page, 846, 646);
  expect(box.x).toBeCloseTo(origin.x - 0.5, 1);
  expect(box.y).toBeCloseTo(origin.y - 0.5, 1);
  expect([box.width, box.height]).toEqual([48, 48]);
  const red = await shown(page, 850, 650, 8, 8);
  for (let i = 0; i < red.length; i += 3) expect([red[i], red[i + 1], red[i + 2]]).toEqual([255, 0, 0]);
  // It follows the pointer, and leaves the desktop with it.
  const next = await desktopPoint(page, 950, 720);
  await page.mouse.move(next.x, next.y);
  await expect.poll(async () => (await cursorState(page)).drawn).toEqual({ x: 950, y: 720 });
  await page.mouse.move(5, 5);
  await expect.poll(async () => (await cursorState(page)).drawn).toBeNull();
  await expect(page.getByTestId('drawn-cursor')).toBeHidden();
  // A shape CSS shows is a CSS cursor again, and nothing is drawn.
  await setShape(page, 16, 16, 0, 0, [0, 0, 255, 255]);
  await page.mouse.move(next.x, next.y);
  await expect.poll(async () => (await cursorState(page)).css).toMatch(/^url\(/);
  expect((await cursorState(page)).drawn).toBeNull();
});

test('an XOR cursor is drawn as the inversion of the desktop under it', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  // 16 × 16, every pixel SWP's inverting one (transparent white), its hot spot at its centre: over
  // the root window at (900, 700), away from the xterm and its blinking cursor.
  await moveAndSettle(page, v, 900, 700);
  await setShape(page, 16, 16, 8, 8, [255, 255, 255, 0]);
  await expect.poll(() => cursorState(page)).toEqual({ drawn: { x: 900, y: 700 }, locked: false, css: 'none' });
  await expect(page.getByTestId('drawn-cursor-invert')).toBeVisible();
  const under = served(v, 892, 692, 16, 16);
  const over = await shown(page, 892, 692, 16, 16);
  for (let i = 0; i < under.length; i++) expect(over[i], `byte ${i}`).toBe(255 - under[i]!);
  // The pixels around it are the desktop's own.
  expect(await shown(page, 920, 692, 16, 16)).toEqual(served(v, 920, 692, 16, 16));
});

/** Enters the session menu's full screen with the mouse locked, then clicks the desktop at (x, y),
 * which locks the pointer there. */
async function lockAt(page: Page, x: number, y: number): Promise<void> {
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-pointer-lock').click();
  await expect.poll(() => page.evaluate(() => document.fullscreenElement !== null)).toBe(true);
  const at = await desktopPoint(page, x, y);
  await page.mouse.click(at.x, at.y);
  await expect.poll(async () => (await cursorState(page)).locked).toBe(true);
}

/** A locked pointer's motion of (dx, dy) CSS pixels. Headless Chromium pairs each mouse move under
 * a lock with its own move back to the centre, so the test dispatches the event a mouse would make,
 * on the element the lock holds. */
async function lockedMove(page: Page, dx: number, dy: number): Promise<void> {
  await desktopElement(page).evaluate(
    (el, [movementX, movementY]: number[]) => {
      const target = (el.shadowRoot ?? document).pointerLockElement;
      if (target === null) throw new Error('the pointer is not locked');
      const type = 'onpointerrawupdate' in window ? 'pointerrawupdate' : 'pointermove';
      target.dispatchEvent(new PointerEvent(type, { movementX: movementX!, movementY: movementY!, bubbles: true, composed: true }));
    },
    [dx, dy],
  );
}

/** Keeps Chromium's own pointer events from the page: headless, it sends moves of its own under a
 * lock, one every few milliseconds, which a mouse at rest doesn't. What a test dispatches goes on. */
async function restingMouse(page: Page): Promise<void> {
  await page.evaluate(() => {
    for (const type of ['pointerrawupdate', 'pointermove']) {
      window.addEventListener(type, (e) => e.isTrusted && e.stopImmediatePropagation(), { capture: true });
    }
  });
}

/** A locked pointer's click with no motion, dispatched as `lockedMove`'s is. */
async function lockedClick(page: Page): Promise<void> {
  await desktopElement(page).evaluate((el) => {
    const target = (el.shadowRoot ?? document).pointerLockElement;
    if (target === null) throw new Error('the pointer is not locked');
    for (const [type, buttons] of [['pointerdown', 1], ['pointerup', 0]] as const) {
      target.dispatchEvent(new PointerEvent(type, { button: 0, buttons, bubbles: true, composed: true }));
    }
  });
}

test("a locked pointer's press goes, unmoved, after its desktop became smaller", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await lockAt(page, 900, 700);
  await restingMouse(page);
  const from = await settledDrawn(page);
  await lockedMove(page, 900 - from.x, 700 - from.y);
  await expect.poll(() => pointerAt(v)).toEqual({ x: 900, y: 700 });
  // Everything sent so far is in: the count stands still.
  let before = -1;
  await expect
    .poll(
      async () => {
        const last = before;
        before = (await pointersSent(page)).length;
        return before === last;
      },
      { intervals: [250] },
    )
    .toBe(true);
  await hookOf(page).desktopSurface(640, 480);
  await lockedClick(page);
  await expect.poll(async () => (await pointersSent(page)).slice(before).map((p) => p.buttons)).toEqual([1, 0]);
  await expect.poll(() => pointerAt(v)).toEqual({ x: 639, y: 479 });
});

test("in full screen a locked pointer's motion reaches an rdp host as relative input", async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await lockAt(page, 300, 200);
  const from = await settledDrawn(page);
  // The host's pointer moves on its own: relative motion moves it from there, where the page
  // draws the cursor from where it was.
  x11(v, 'xdotool', ['mousemove', '500', '500']);
  await lockedMove(page, 7, 3);
  await expect.poll(async () => (await cursorState(page)).drawn).toEqual({ x: from.x + 7, y: from.y + 3 });
  await expect(page.getByTestId('drawn-cursor')).toBeVisible();
  await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: 507, y: 503 });
  await lockedMove(page, -2, 4);
  await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: 505, y: 507 });
  // A click under the lock reaches the host: a press and a release, as relative events.
  const before = (await hookOf(page).desktopPointer()).sent.length;
  await page.mouse.down();
  await page.mouse.up();
  await expect
    .poll(async () => (await hookOf(page).desktopPointer()).sent.slice(before).map((p) => p.buttons))
    .toContain(1);
  expect((await cursorState(page)).locked).toBe(true);
  // Escape lets the lock go, as the browser's banner says: the full screen's keyboard lock gives
  // the key to the page, which unlocks the pointer and doesn't send it. The drawn cursor is gone,
  // and the page's pointer is its own again, still in full screen. Held, its repeats aren't sent,
  // nor its release: under the keyboard lock Chrome sends Escape's repeats as keydowns with
  // `repeat` false, as these are.
  const keysBefore = (await desktopKeys(page)).length;
  const cdp = await page.context().newCDPSession(page);
  const escape = { key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, autoRepeat: false };
  for (let i = 0; i < 3; i++) {
    await cdp.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...escape });
    await expect.poll(async () => (await cursorState(page)).locked).toBe(false);
  }
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', ...escape });
  await expect.poll(() => cursorState(page)).toMatchObject({ locked: false, drawn: null });
  expect(await page.evaluate(() => document.fullscreenElement !== null)).toBe(true);
  // The next Escape, unlocked, is the desktop's.
  await page.keyboard.press('Escape');
  await expect
    .poll(async () => (await desktopKeys(page)).slice(keysBefore).map((k) => [k.keysym, k.down]))
    .toEqual([
      [ESCAPE, true],
      [ESCAPE, false],
    ]);
  // A click locks it again; leaving full screen lets it go.
  const at = await desktopPoint(page, 400, 300);
  await page.mouse.click(at.x, at.y);
  await expect.poll(async () => (await cursorState(page)).locked).toBe(true);
  await page.evaluate(() => document.exitFullscreen());
  await expect.poll(async () => (await cursorState(page)).locked).toBe(false);
  expect(await page.evaluate(() => document.pointerLockElement)).toBeNull();
  // Out of that full screen a click doesn't lock it.
  await page.mouse.click(at.x, at.y);
  expect((await cursorState(page)).locked).toBe(false);
});

test("in full screen a locked pointer's motion reaches a vnc desktop as the drawn cursor's positions", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  await lockAt(page, 300, 200);
  const from = await settledDrawn(page);
  // The host's pointer moves on its own: the next motion puts it where the page draws the cursor.
  x11(v, 'xdotool', ['mousemove', '500', '500']);
  await lockedMove(page, 7, 3);
  await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: from.x + 7, y: from.y + 3 });
  // A host that hides its cursor (a 0 × 0 shape, as a program that takes the mouse does) has none
  // drawn; its next shape is drawn again.
  await setShape(page, 0, 0, 0, 0, []);
  await expect.poll(async () => (await cursorState(page)).drawn).toBeNull();
  await setShape(page, 16, 16, 0, 0, [0, 0, 255, 255]);
  await expect.poll(async () => (await cursorState(page)).drawn).toEqual({ x: from.x + 7, y: from.y + 3 });
  // Kept on the desktop: far past its corner, the cursor stops at it.
  await lockedMove(page, -5000, -5000);
  await expect.poll(async () => (await cursorState(page)).drawn).toEqual({ x: 0, y: 0 });
  await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: 0, y: 0 });
  // Escape lets the lock go; if the desktop loses the keyboard before the key's release, the
  // release goes elsewhere, and the next Escape, once the desktop has the keyboard again, is the
  // desktop's.
  const keysBefore = (await desktopKeys(page)).length;
  await page.keyboard.down('Escape');
  await expect.poll(async () => (await cursorState(page)).locked).toBe(false);
  await desktopInput(page).blur();
  await page.keyboard.up('Escape');
  await desktopInput(page).focus();
  await page.keyboard.press('Escape');
  await expect
    .poll(async () => (await desktopKeys(page)).slice(keysBefore).map((k) => [k.keysym, k.down]))
    .toEqual([
      [ESCAPE, true],
      [ESCAPE, false],
    ]);
  await page.evaluate(() => document.exitFullscreen());
});
