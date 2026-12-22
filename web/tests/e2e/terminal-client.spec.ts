import { type Page, expect, test } from '@playwright/test';
import path from 'node:path';

import type { CellView } from './hook-types.ts';
import { hookOf, openAppShell, screenText, typeLine, withHook } from './app-helpers.ts';
import { PROMPT, gatewaySnapshot, lastLine, normalize } from './helpers.ts';

// The browser's emulator. A program's colour changes reach the browser resolved into
// the cells plus `Diff.colors`, black is exact, and a crashed emulator is replaced and resynced.
// In the app, through its test hook.

const TERMDATA = path.resolve('..', 'testdata', 'term');
/** ghostty-web's default theme (theme.ts): foreground, background, cursor, red. */
const THEME = { fg: 0xd4d4d4, bg: 0x1e1e1e, cursor: 0xffffff, red: 0xcd3131 };

function cell(page: Page, col: number, row: number): Promise<CellView | null> {
  return hookOf(page).cell(col, row);
}

function colors(page: Page): Promise<[number, number, number]> {
  return hookOf(page).colors();
}

/** The row (0-based) whose text is exactly `line`, or -1. */
async function rowOf(page: Page, line: string): Promise<number> {
  return (await screenText(page)).split('\n').indexOf(line);
}

test("programs' colours reach the browser", async ({ page }) => {
  await openAppShell(page);
  // The markers are printed by printf, so the typed command never matches them.
  await typeLine(
    page,
    "printf '\\e]4;1;#d33682\\a\\e]10;#93a1a1\\a\\e]11;rgb:00/2b/36\\a\\e]12;#dc322f\\a\\e[31mR%sD\\e[0m P%sN\\n' E LAI",
  );
  await expect.poll(() => rowOf(page, 'RED PLAIN')).toBeGreaterThanOrEqual(0);
  const row = await rowOf(page, 'RED PLAIN');
  await expect.poll(() => colors(page)).toEqual([0x93a1a1, 0x002b36, 0xdc322f]);
  await expect.poll(async () => (await cell(page, 0, row))?.fg).toBe(0xd33682);
  expect(await cell(page, 0, row)).toMatchObject({ text: 'R', fg: 0xd33682, bg: 0x002b36 });
  expect(await cell(page, 4, row)).toMatchObject({ text: 'P', fg: 0x93a1a1, bg: 0x002b36 });

  // The gateway answers an OSC 11 query with the background the browser shows.
  await typeLine(page, `bash ${path.join(TERMDATA, 'query.sh')}`);
  await expect.poll(() => screenText(page)).toMatch(/^REPLIES bg=/m);
  expect(await screenText(page)).toMatch(/^REPLIES bg=rgb:0000\/2b2b\/3636 /m);

  // The resets bring back the theme, the palette's red included.
  await typeLine(page, "printf '\\e]104\\a\\e]110\\a\\e]111\\a\\e]112\\aRE%s\\n' SET");
  await expect.poll(() => screenText(page)).toMatch(/^RESET$/m);
  await expect.poll(() => colors(page)).toEqual([THEME.fg, THEME.bg, THEME.cursor]);
  const back = await rowOf(page, 'RED PLAIN');
  await expect.poll(async () => (await cell(page, 0, back))?.fg).toBe(THEME.red);
  expect(await cell(page, 0, back)).toMatchObject({ text: 'R', fg: THEME.red, bg: THEME.bg });
  expect(await cell(page, 4, back)).toMatchObject({ text: 'P', fg: THEME.fg, bg: THEME.bg });
});

/** The canvas's device pixels inside cell (col, row), inset by a pixel, as [r, g, b] triples. */
async function cellPixels(page: Page, col: number, row: number): Promise<number[][]> {
  await withHook(page);
  return page.getByTestId('app-session-terminal').locator('canvas').first().evaluate(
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
      const data = canvas
        .getContext('2d')!
        .getImageData(x0, y0, Math.floor(w) - 2, Math.floor(h) - 2).data;
      const out: number[][] = [];
      for (let i = 0; i < data.length; i += 4) out.push([data[i]!, data[i + 1]!, data[i + 2]!]);
      return out;
    },
    [col, row],
  );
}

test('palette black renders black', async ({ page }) => {
  await openAppShell(page);
  // Two SGR 40 cells, a gap, then SGR 30 text on SGR 47: an X and a full block (U+2588), whose
  // ink covers whole device pixels.
  await typeLine(page, "printf '\\e[40m  \\e[0m|\\e[30;47mX\\342\\226\\210\\e[0m|%s\\n' BLACK");
  await expect.poll(() => screenText(page)).toMatch(/^ {2}\|X█\|BLACK$/m);
  const row = (await screenText(page)).split('\n').findIndex((l) => l.endsWith('|BLACK'));
  expect(await cell(page, 0, row)).toMatchObject({ bg: 0x000000 });
  expect(await cell(page, 3, row)).toMatchObject({ text: 'X', fg: 0x000000, bg: 0xe5e5e5 });
  // The SGR 40 cell's background is drawn exactly black, not skipped.
  await expect
    .poll(async () => (await cellPixels(page, 1, row)).every(([r, g, b]) => r === 0 && g === 0 && b === 0))
    .toBe(true);
  // The SGR 30 text's ink is exactly black, on the white background.
  const black = ([r, g, b]: number[]) => r === 0 && g === 0 && b === 0;
  await expect
    .poll(async () => ({
      x: (await cellPixels(page, 3, row)).some(([r, g, b]) => r === 0xe5 && g === 0xe5 && b === 0xe5),
      block: (await cellPixels(page, 4, row)).filter(black).length > 4,
    }))
    .toEqual({ x: true, block: true });
});

test('the terminal recovers when its emulator crashes', async ({ page }) => {
  const warnings: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'warning') warnings.push(m.text());
  });
  await openAppShell(page);
  const id = (await hookOf(page).state())?.session ?? '';
  await hookOf(page).failNextWrite();
  // The next diff (Enter's new prompt) fails to write. Keys typed while the client reconnects
  // to resync are dropped, so the next command waits for the resync.
  await page.getByTestId('app-session-terminal').click();
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await hookOf(page).stats()).resyncs).toBe(1);
  await expect.poll(async () => (await hookOf(page).net())?.status).toBe('connected');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  await typeLine(page, 'echo recovered-$((6*7))');
  await expect.poll(() => screenText(page)).toMatch(/^recovered-42$/m);
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  await expect
    .poll(async () => {
      const ours = normalize(await hookOf(page).terminalSnapshot());
      const theirs = normalize(await gatewaySnapshot(page, id));
      return ours === theirs ? 'same' : `browser ${ours}\ngateway ${theirs}`;
    })
    .toBe('same');
  expect((await hookOf(page).stats()).resyncs).toBe(1);
  expect(warnings.filter((w) => w.includes('resyncing'))).toHaveLength(1);
  // Typing still works.
  await typeLine(page, 'echo still-$((6*7))');
  await expect.poll(() => screenText(page)).toMatch(/^still-42$/m);
});
