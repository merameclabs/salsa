import { type Page, expect, test } from '@playwright/test';

import { hookOf, openAppShell, screenText, typeLine, withHook } from './app-helpers.ts';
import { PROMPT, lastLine } from './helpers.ts';

// A terminal is drawn only when its picture changes, from animation frames that are asked for
// only then (still.ts, emulator.ts's `ownRenderLoop`, link.ts). An idle terminal asks the browser
// for no frame but its cursor's blink; and everything ghostty-web used to draw from its own
// frame loop is still drawn: an echo, the blink, a selection, a place in the scrollback. Each is
// read from the canvas's own pixels, which is what a frame that didn't come would leave stale.

/** The terminal's canvas, as a PNG's data URL: the picture a person sees. */
function picture(page: Page): Promise<string> {
  return page
    .getByTestId('app-session-terminal')
    .locator('canvas')
    .first()
    .evaluate((c) => (c as HTMLCanvasElement).toDataURL());
}

/** The colours of the canvas's device pixels inside cell (col, row), inset by a pixel, each as
 * 0xRRGGBB, counted. */
async function cellColours(page: Page, col: number, row: number): Promise<Map<number, number>> {
  await withHook(page);
  const pixels = await page
    .getByTestId('app-session-terminal')
    .locator('canvas')
    .first()
    .evaluate(
      (element, [c, r]) => {
        const canvas = element as HTMLCanvasElement;
        const hook = window.__salsaAppTest.of(canvas);
        const rect = canvas.getBoundingClientRect();
        const scale = canvas.width / rect.width;
        const centre = hook.cellCenter(c!, r!);
        const left = hook.cellCenter(c! - 1, r!);
        const above = hook.cellCenter(c!, r! - 1);
        const w = (centre.x - left.x) * scale;
        const h = (centre.y - above.y) * scale;
        const x0 = Math.ceil((centre.x - rect.left) * scale - w / 2) + 1;
        const y0 = Math.ceil((centre.y - rect.top) * scale - h / 2) + 1;
        return [...canvas.getContext('2d')!.getImageData(x0, y0, Math.floor(w) - 2, Math.floor(h) - 2).data];
      },
      [col, row],
    );
  const colours = new Map<number, number>();
  for (let i = 0; i < pixels.length; i += 4) {
    const rgb = (pixels[i]! << 16) | (pixels[i + 1]! << 8) | pixels[i + 2]!;
    colours.set(rgb, (colours.get(rgb) ?? 0) + 1);
  }
  return colours;
}

/** Where the cursor is at the bare prompt: the cell after `salsa-test$ `, on the last line. */
async function promptCursor(page: Page): Promise<{ col: number; row: number }> {
  const lines = (await screenText(page)).trimEnd().split('\n');
  expect(lines.at(-1)).toBe(PROMPT);
  return { col: PROMPT.length + 1, row: lines.length - 1 };
}

test("a terminal nobody types at asks for no animation frame but its cursor's blink", async ({ page }) => {
  await openAppShell(page);
  const { cols } = await hookOf(page).terminalSize();
  // The open's own frames first.
  await page.waitForTimeout(1000);
  const idle = await page.evaluate(async () => {
    let frames = 0;
    let text = 0;
    const raf = window.requestAnimationFrame;
    window.requestAnimationFrame = (f) => {
      frames += 1;
      return raf.call(window, f);
    };
    const fillText = CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText = function (this: CanvasRenderingContext2D, ...args: Parameters<typeof fillText>) {
      text += 1;
      fillText.apply(this, args);
    };
    await new Promise((done) => setTimeout(done, 3000));
    window.requestAnimationFrame = raf;
    CanvasRenderingContext2D.prototype.fillText = fillText;
    return { frames, text };
  });
  // Three seconds are 180 frames of a loop that never stops, each drawing the cursor's row. The
  // blink flips five or six times, and each flip is a frame that draws that row once; the round
  // trip's probe and the page's own work may ask for a few more frames, and draw nothing.
  expect(idle.frames).toBeGreaterThanOrEqual(3);
  expect(idle.frames).toBeLessThanOrEqual(30);
  expect(idle.text).toBeGreaterThanOrEqual(3);
  expect(idle.text).toBeLessThanOrEqual(10 * cols);
});

test("the cursor's blink is drawn: its cell is the cursor's colour, then the background's, and again", async ({ page }) => {
  await openAppShell(page);
  const { col, row } = await promptCursor(page);
  const [, background, cursor] = await hookOf(page).colors();
  const filled = async () => {
    const colours = await cellColours(page, col, row);
    return colours.size === 1 ? (colours.has(cursor) ? 'cursor' : colours.has(background) ? 'background' : 'other') : 'mixed';
  };
  for (const phase of ['cursor', 'background', 'cursor', 'background']) await expect.poll(filled, { intervals: [50] }).toBe(phase);
});

test('an echo, a selection and a place in the scrollback are each drawn on the canvas', async ({ page }) => {
  await openAppShell(page);
  const { col, row } = await promptCursor(page);
  const [, background] = await hookOf(page).colors();

  // An echo: the typed character's ink in the cell the cursor was in, which was one colour (the
  // cursor's or the background's) and is now the background and the shades of a glyph's edge.
  const inked = async (r: number) => {
    const colours = await cellColours(page, col, r);
    return colours.size > 1 && colours.has(background);
  };
  await page.locator('[data-testid="app-session-terminal"]:not([hidden])').click();
  expect(await inked(row)).toBe(false);
  await page.keyboard.type('W');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(`${PROMPT} W`);
  await expect.poll(() => inked(row)).toBe(true);
  await page.keyboard.press('Control+U');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);

  // A selection: the blank cell after the prompt, dragged over, is filled with the selection's
  // colour, and with the background's again at a click elsewhere.
  const hook = hookOf(page);
  const blank = PROMPT.length;
  const fill = async (): Promise<number | null> => {
    const colours = await cellColours(page, blank, row);
    return colours.size === 1 ? [...colours.keys()][0]! : null;
  };
  const from = await hook.cellCenter(0, row);
  const to = await hook.cellCenter(blank, row);
  expect(await fill()).toBe(background);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 5 });
  await page.mouse.up();
  expect(await hook.selection()).toContain(PROMPT);
  await expect.poll(async () => [null, background].includes(await fill())).toBe(false);
  const away = await hook.cellCenter(30, 0);
  await page.mouse.click(away.x, away.y);
  expect(await hook.selection()).toBe('');
  await expect.poll(fill).toBe(background);

  // The scrollback: a wheel turn back shows other lines, and the picture comes to rest there;
  // output brings the bottom back.
  await typeLine(page, 'for i in $(seq 1 200); do echo STILL-$i; done');
  await expect.poll(() => screenText(page)).toContain('STILL-200');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  const settled = async (): Promise<string> => {
    let before = await picture(page);
    await expect
      .poll(
        async () => {
          const now = await picture(page);
          const same = now === before;
          before = now;
          return same;
        },
        { intervals: [700] },
      )
      .toBe(true);
    return before;
  };
  // The bottom's pictures, to tell a scrolled one from: its cursor's two phases, once the
  // scrollbar the output brought has faded.
  await page.waitForTimeout(3000);
  const bottom = new Set<string>();
  for (let i = 0; i < 16; i++) {
    bottom.add(await picture(page));
    await page.waitForTimeout(100);
  }
  expect(bottom.size).toBe(2);
  const middle = await hook.cellCenter(20, 5);
  await page.mouse.move(middle.x, middle.y);
  await page.mouse.wheel(0, -600);
  await expect.poll(async () => bottom.has(await picture(page))).toBe(false);
  expect(bottom.has(await settled())).toBe(false);
  await page.keyboard.type('x');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(`${PROMPT} x`);
  await expect.poll(async () => inked((await screenText(page)).trimEnd().split('\n').length - 1)).toBe(true);
});
