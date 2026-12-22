import { type Page, expect, test } from '@playwright/test';

import { hookOf, openAppShell, screenText, typeLine } from './app-helpers.ts';
import { PROMPT, lastLine } from './helpers.ts';

// Selecting with the mouse near a terminal's top and bottom edges. ghostty-web scrolls while a
// drag is within 30 px of either edge (two rows), and its timer moved the selection's end to the
// edge row every 50 ms even with nothing to scroll (`installEdgeSelection` in emulator.ts). A
// person holds still before letting go, so each drag here does, for longer than a few ticks.

/** How long a drag is held still before its release: four of ghostty-web's ticks. */
const HOLD_MS = 200;

/** Runs `command`, whose last output line is `sentinel`, and waits for the prompt after it. */
async function run(page: Page, command: string, sentinel: string): Promise<string[]> {
  await typeLine(page, command);
  await expect
    .poll(async () => {
      const lines = (await screenText(page)).trimEnd().split('\n');
      return lines.at(-1) === PROMPT && lines.at(-2) === sentinel;
    })
    .toBe(true);
  return (await screenText(page)).split('\n');
}

/** Drags along `row` from cell `from` to cell `to`, holds still, and releases: the selection
 * while held, which is also the one after the release. */
async function dragAlong(page: Page, row: number, from: number, to: number): Promise<string> {
  const hook = hookOf(page);
  const a = await hook.cellCenter(from, row);
  const b = await hook.cellCenter(to, row);
  await page.mouse.move(a.x, a.y);
  await page.mouse.down();
  await page.mouse.move(b.x, b.y, { steps: 5 });
  await page.waitForTimeout(HOLD_MS);
  const held = await hook.selection();
  await page.mouse.up();
  expect(await hook.selection()).toBe(held);
  return held;
}

test('a drag along either of the first two rows, held still, selects what it was over', async ({ page }) => {
  await openAppShell(page);
  const lines = await run(page, "printf 'EDGE-%s-ROW\\n' $((6*7))", 'EDGE-42-ROW');
  // A session just opened: the command on the first row, its output on the second, nothing above.
  expect(lines[0]).toContain(PROMPT);
  expect(lines[1]).toBe('EDGE-42-ROW');
  expect(await hookOf(page).scrollbackLines()).toEqual([]);
  expect(await dragAlong(page, 1, 0, 6)).toBe('EDGE-42');
  expect(await dragAlong(page, 1, 10, 5)).toBe('42-ROW');
  expect(await dragAlong(page, 0, 0, 4)).toBe('salsa');
});

test('a drag along either of the last two rows of a full screen, held still, selects what it was over', async ({ page }) => {
  await openAppShell(page);
  const lines = await run(page, "for i in $(seq 1 80); do echo FILL-$i; done; printf 'LAST-%s-ROW\\n' $((6*7))", 'LAST-42-ROW');
  const { rows } = await hookOf(page).terminalSize();
  expect(lines).toHaveLength(rows);
  expect(lines[rows - 2]).toBe('LAST-42-ROW');
  expect(lastLine(lines.join('\n'))).toBe(PROMPT);
  expect((await hookOf(page).scrollbackLines()).length).toBeGreaterThan(0);
  expect(await dragAlong(page, rows - 2, 0, 6)).toBe('LAST-42');
  expect(await dragAlong(page, rows - 2, 10, 5)).toBe('42-ROW');
  expect(await dragAlong(page, rows - 1, 0, 4)).toBe('salsa');
});

test('a drag held at the top edge of a terminal with scrollback scrolls up and extends the selection', async ({ page }) => {
  await openAppShell(page);
  const lines = await run(page, "for i in $(seq 1 80); do echo ROW-$i-; done; printf 'FULL-%s\\n' $((6*7))", 'FULL-42');
  const hook = hookOf(page);
  const began = lines[5]!;
  expect(began).toMatch(/^ROW-\d+-$/);
  const from = await hook.cellCenter(4, 5);
  const edge = await hook.cellCenter(4, 1);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(edge.x, edge.y, { steps: 5 });
  // Held on the second row: the terminal scrolls up, three lines a tick, and the selection grows
  // to the first shown row each time, until the scrollback's first line is in it.
  await expect.poll(() => hook.selection()).toMatch(/^ROW-1-$/m);
  await page.mouse.up();
  const selected = await hook.selection();
  expect(selected).toMatch(/^ROW-1-$/m);
  expect(selected.endsWith(`\n${began.slice(0, 5)}`)).toBe(true);
  // Scrolled to its top, the terminal has nothing further up: a drag along its second row, where
  // the first line of output is now, selects what it was over.
  expect(await dragAlong(page, 1, 0, 4)).toBe('ROW-1');
});

test('a quick drag out past the top of a terminal with no scrollback selects from the first row’s start', async ({ page }) => {
  await openAppShell(page);
  const lines = await run(page, "printf 'ONE-%s\\nTWO-%s\\n' $((6*7)) $((6*7))", 'TWO-42');
  expect(lines[1]).toBe('ONE-42');
  expect(lines[2]).toBe('TWO-42');
  const hook = hookOf(page);
  const from = await hook.cellCenter(2, 2);
  const top = await hook.cellCenter(2, 0);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  // In one move from the third row to above the terminal: the pointer is past the first row, so
  // ghostty-web ends the selection at that row's start. That path isn't `installEdgeSelection`'s.
  await page.mouse.move(from.x + 40, top.y - 20);
  const whole = `${lines[0]!.trimEnd()}\nONE-42\nTWO`;
  await expect.poll(() => hook.selection()).toBe(whole);
  await page.waitForTimeout(HOLD_MS);
  await page.mouse.up();
  expect(await hook.selection()).toBe(whole);
});
