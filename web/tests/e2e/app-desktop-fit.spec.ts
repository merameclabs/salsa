// A desktop larger than its panel opens fitted to it, as Guacamole's auto-fit, and
// the Session menu's Zoom switches it to 100% and back. At either, a click lands on the desktop
// pixel under the browser's pointer: xev on the testenv's root window says where each press was.
//
// The testenv's desktop is 1600 × 1000, larger than the panel the 1280 × 800 window gives it on
// both sides; its xterm is at its top left (100 × 30 cells), so every press below is on the root.

import { type ChildProcess, spawn } from 'node:child_process';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, focused, panel, panelDrawn, panelOpen } from './app-helpers.ts';
import { desktopResize } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, xEnv } from './desktop-helpers.ts';

test.use({ viewport: { width: 1280, height: 800 } });

const WIDTH = 1600;
const HEIGHT = 1000;

let desktop: Desktop | undefined;
let xev: ChildProcess | undefined;
test.afterEach(async () => {
  xev?.kill();
  xev = undefined;
  await desktop?.done();
  desktop = undefined;
});

/** The desktop's box in the panel, its shown canvas's, and whether the box scrolls. */
interface Shown {
  box: { left: number; top: number; width: number; height: number };
  canvas: { left: number; top: number; width: number; height: number };
  scrolls: boolean;
}

async function shown(p: Locator): Promise<Shown> {
  return p.getByTestId('app-session-desktop').evaluate((e) => {
    const root = e.shadowRoot!;
    const box = root.querySelector<HTMLElement>('.desktop')!;
    const canvas = [...root.querySelectorAll<HTMLElement>('canvas[part="screen"]')].find((c) => !c.hidden)!;
    const rect = (el: Element) => {
      const r = el.getBoundingClientRect();
      return { left: r.left, top: r.top, width: r.width, height: r.height };
    };
    return {
      box: rect(box),
      canvas: rect(canvas),
      scrolls: box.scrollWidth > box.clientWidth || box.scrollHeight > box.clientHeight,
    };
  });
}

/** Waits until the desktop is fitted to its box: whole in it, one side filling it, its aspect
 * kept, nothing to scroll. */
async function fitted(p: Locator): Promise<Shown> {
  await expect
    .poll(
      async () => {
        const s = await shown(p);
        const inside = s.canvas.width <= s.box.width + 0.5 && s.canvas.height <= s.box.height + 0.5;
        const fills = Math.abs(s.canvas.width - s.box.width) < 1 || Math.abs(s.canvas.height - s.box.height) < 1;
        const aspect = Math.abs(s.canvas.width / s.canvas.height - WIDTH / HEIGHT) < 0.01;
        return inside && fills && aspect && !s.scrolls ? 'fitted' : JSON.stringify(s);
      },
      { timeout: 5000 },
    )
    .toBe('fitted');
  return shown(p);
}

/** Chooses a Session menu item; the keyboard goes back to the desktop. */
async function choose(page: Page, p: Locator, item: string): Promise<void> {
  await p.getByTestId('app-session-menu').click();
  await p.getByTestId(`app-session-menu-${item}`).click();
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
}

/** The Zoom items' states: [Fit to window, Actual size (100%)], the menu opened and closed. */
async function zoomChecked(page: Page, p: Locator): Promise<(string | null)[]> {
  await p.getByTestId('app-session-menu').click();
  const items = [p.getByTestId('app-session-menu-zoom-fit'), p.getByTestId('app-session-menu-zoom-100')];
  for (const item of items) await expect(item).toHaveAttribute('role', 'menuitemradio');
  const states = await Promise.all(items.map((i) => i.getAttribute('aria-checked')));
  await page.keyboard.press('Escape');
  await expect(p.getByTestId('app-session-menu-list')).toBeHidden();
  return states;
}

/** xev's left-button presses on the root window, as root coordinates, in order. */
function rootPresses(out: string): string[] {
  const at: string[] = [];
  for (const block of out.split('\n\n')) {
    if (!block.startsWith('ButtonPress') || !/button 1,/.test(block)) continue;
    const m = /root:\((\d+),(\d+)\)/.exec(block);
    if (m !== null) at.push(`${m[1]},${m[2]}`);
  }
  return at;
}

/** The desktop pixel under the page point (`x`, `y`): the canvas's box shows the whole surface. */
function under(s: Shown, x: number, y: number): string {
  const px = Math.floor(((x - s.canvas.left) * WIDTH) / s.canvas.width);
  const py = Math.floor(((y - s.canvas.top) * HEIGHT) / s.canvas.height);
  return `${px},${py}`;
}

/** The page point at whole CSS pixels nearest the centre of desktop pixel (`x`, `y`), and the
 * desktop pixel under that point, which is near the one aimed at. */
function aim(s: Shown, x: number, y: number): { at: { x: number; y: number }; pixel: string } {
  const k = WIDTH / s.canvas.width;
  const at = { x: Math.round(s.canvas.left + (x + 0.5) / k), y: Math.round(s.canvas.top + (y + 0.5) / k) };
  const pixel = under(s, at.x, at.y);
  const [px, py] = pixel.split(',').map(Number) as [number, number];
  expect(Math.abs(px - x) <= k && Math.abs(py - y) <= k, `${pixel} is the pixel under the point aimed at ${x},${y}`).toBe(true);
  return { at, pixel };
}

/** Clicks the page near each desktop pixel of `pixels`, and expects each press on the desktop pixel
 * under the pointer. */
async function clicksLand(page: Page, p: Locator, out: () => string, pixels: [number, number][]): Promise<void> {
  const s = await shown(p);
  const before = rootPresses(out()).length;
  const want: string[] = [];
  for (const [x, y] of pixels) {
    const { at, pixel } = aim(s, x, y);
    want.push(pixel);
    await page.mouse.click(at.x, at.y);
  }
  await expect.poll(() => rootPresses(out()).slice(before), { timeout: 3000 }).toEqual(want);
}

test('a vnc desktop larger than its panel opens fitted, a click lands on the pixel under it fitted and at 100%, and the Session menu switches between them @app', async ({ page }) => {
  test.setTimeout(60_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  await page.goto(appUrl(`targets/${desktop.target}`));
  const p = panel(page, desktop.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);

  // It opens fitted, scaled down, never shown as a desktop that scrolls.
  const fit = await fitted(p);
  expect(fit.canvas.width).toBeLessThan(WIDTH);
  // Where the panel is larger than the fitted desktop, the desktop stands in its middle, the room
  // left over the same on both sides (to a pixel: it stands on whole ones); the room is the
  // page's colour, not a band of another.
  const spare = { x: fit.box.width - fit.canvas.width, y: fit.box.height - fit.canvas.height };
  expect(Math.max(spare.x, spare.y), JSON.stringify(fit)).toBeGreaterThan(8);
  expect(Math.abs(fit.canvas.left - fit.box.left - spare.x / 2), JSON.stringify(fit)).toBeLessThanOrEqual(1);
  expect(Math.abs(fit.canvas.top - fit.box.top - spare.y / 2), JSON.stringify(fit)).toBeLessThanOrEqual(1);
  expect(fit.scrolls).toBe(false);
  const around = await p.getByTestId('app-session-desktop').evaluate((e) => {
    const probe = document.createElement('span');
    probe.style.color = 'var(--salsa-color-sunken)';
    e.parentElement!.append(probe);
    const page = getComputedStyle(probe).color;
    probe.remove();
    return { box: getComputedStyle(e.shadowRoot!.querySelector('.box')!).backgroundColor, page };
  });
  expect(around.box).toBe(around.page);
  expect((await desktopResize(page)).shown).toBeCloseTo(WIDTH / fit.canvas.width, 3);
  expect(await zoomChecked(page, p)).toEqual(['true', 'false']);

  let out = '';
  xev = spawn('xev', ['-root', '-event', 'button'], { env: xEnv(desktop.vnc.display) });
  xev.stdout!.on('data', (d: Buffer) => {
    out += d.toString();
  });
  // xev has no ready signal: click (on the root) until its first press shows. Those clicks' later
  // presses may still be on their way, so one more click, elsewhere: once its press is the last,
  // every earlier one has come (the pointer's path to the desktop keeps their order).
  await expect
    .poll(
      async () => {
        await page.mouse.click(fit.canvas.left + fit.canvas.width - 5, fit.canvas.top + fit.canvas.height - 5);
        return rootPresses(out).length > 0;
      },
      { timeout: 5000 },
    )
    .toBe(true);
  const mark = aim(fit, 1100, 900);
  await page.mouse.click(mark.at.x, mark.at.y);
  await expect.poll(() => rootPresses(out).at(-1), { timeout: 3000 }).toBe(mark.pixel);
  const pixels: [number, number][] = [
    [900, 700],
    [1210, 560],
    [WIDTH - 41, HEIGHT - 23],
  ];
  await clicksLand(page, p, () => out, pixels);

  // 100%: one CSS pixel a desktop pixel, the box scrolling; a click lands on the pixel under it,
  // the box scrolled to its far corner too.
  await choose(page, p, 'zoom-100');
  await expect.poll(async () => (await shown(p)).canvas.width).toBe(WIDTH);
  const actual = await shown(p);
  expect(actual.canvas.height).toBe(HEIGHT);
  expect(actual.scrolls).toBe(true);
  // Larger than its panel, it starts at the panel's top left: all of it can be scrolled to.
  expect(Math.abs(actual.canvas.left - actual.box.left)).toBeLessThanOrEqual(1);
  expect(Math.abs(actual.canvas.top - actual.box.top)).toBeLessThanOrEqual(1);
  expect((await desktopResize(page)).shown).toBe(1);
  expect(await zoomChecked(page, p)).toEqual(['false', 'true']);
  await clicksLand(page, p, () => out, [[900, 500]]);
  await p.getByTestId('app-session-desktop').evaluate((e) => {
    const box = e.shadowRoot!.querySelector<HTMLElement>('.desktop')!;
    box.scrollTo(box.scrollWidth, box.scrollHeight);
  });
  await expect.poll(async () => (await shown(p)).canvas.left).toBeLessThan(actual.canvas.left - 100);
  await clicksLand(page, p, () => out, [[WIDTH - 41, HEIGHT - 23]]);

  // Fit again, and it follows the window.
  await choose(page, p, 'zoom-fit');
  const again = await fitted(p);
  expect(again.canvas.width).toBeCloseTo(fit.canvas.width, 0);
  await page.setViewportSize({ width: 1000, height: 700 });
  const smaller = await fitted(p);
  expect(smaller.canvas.width).toBeLessThan(again.canvas.width);
  await clicksLand(page, p, () => out, pixels);
  expect(await zoomChecked(page, p)).toEqual(['true', 'false']);
});

// The navigation is beside the page, collapsed in a session, where the app had a banner
// across the top: the same desktop in the same window is shown larger than it was. The size
// before is what this test measured on the commit before the item (a 53 px banner over a
// 1232 × 554 panel): the 1600 × 1000 desktop fitted to 886 × 554.
const BEFORE_UX_SHELL = { width: 886, height: 554 };

test("a desktop session's screen at 1280 × 800 is larger than it was under the banner across the top @app", async ({ page }) => {
  test.setTimeout(60_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--size', `${WIDTH}x${HEIGHT}`]);
  await page.goto(appUrl(`targets/${desktop.target}`));
  const p = panel(page, desktop.target);
  await panelOpen(p, 30_000);
  await panelDrawn(p);
  // Collapsed, with nothing chosen, and the page doesn't scroll for it.
  await expect(page.getByTestId('app-shell')).toHaveAttribute('data-nav', 'rail');
  const fit = await fitted(p);
  expect(fit.canvas.width, JSON.stringify(fit)).toBeGreaterThan(BEFORE_UX_SHELL.width + 40);
  expect(fit.canvas.height, JSON.stringify(fit)).toBeGreaterThan(BEFORE_UX_SHELL.height + 25);
  expect(fit.canvas.width * fit.canvas.height).toBeGreaterThan(1.1 * BEFORE_UX_SHELL.width * BEFORE_UX_SHELL.height);
  expect(fit.canvas.left + fit.canvas.width).toBeLessThanOrEqual(1280);
  expect(fit.canvas.top + fit.canvas.height).toBeLessThanOrEqual(800);
  expect(await page.evaluate(() => [document.documentElement.scrollWidth, document.documentElement.scrollHeight])).toEqual([1280, 800]);
});
