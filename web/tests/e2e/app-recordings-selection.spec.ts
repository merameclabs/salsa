// Selecting with the mouse in a terminal recording's player: the player's terminal is
// ghostty-web's too, in `<salsa-player>`'s shadow root.
// - Near its top edge: ghostty-web's drag near an edge ended at the edge row with nothing to
//   scroll (`installEdgeSelection` in emulator.ts; the live terminal's tests are
//   terminal-selection.spec.ts). ghostty-web copies a selection as the button is released, which
//   is what the first test reads.
// - After the release: ghostty-web cleared the selection at the click that ends the drag, whose
//   target at the document is the shadow root's host (`installShadowSelection`), so nothing
//   stayed highlighted. The player's hook reads the selection (`selection()`).

import { type Page, expect, test } from '@playwright/test';

import { appUrl, playerHook } from './app-helpers.ts';
import { recordTerminal, screenText } from './app-recordings-helpers.ts';
import { salsaUrl } from './helpers.ts';

/** Records a terminal, opens its recording at its last screen (the command on the first row, its
 * output on the second), and answers the output and the middle of the second row's ends. */
async function secondRowAtEnd(page: Page): Promise<{ line: string; left: { x: number; y: number }; right: { x: number; y: number } }> {
  const { id, line } = await recordTerminal(page);
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const seek = page.getByTestId('app-player-seek');
  await seek.focus();
  await page.keyboard.press('End');
  await expect.poll(() => screenText(page)).toContain(line);
  const lines = (await screenText(page)).split('\n');
  expect(lines[1]).toBe(line);
  const canvas = page.getByTestId('app-player-element').locator('canvas').first();
  await canvas.scrollIntoViewIfNeeded();
  const box = (await canvas.boundingBox())!;
  const y = box.y + (1.5 * box.height) / lines.length;
  return { line, left: { x: box.x + 2, y }, right: { x: box.x + box.width - 2, y } };
}

test('a drag along the second row of a terminal recording, held still, copies what it was over @app', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: salsaUrl() });
  const { line, left, right } = await secondRowAtEnd(page);
  await page.evaluate(() => navigator.clipboard.writeText(''));
  // The whole row, left to right, then still for four of ghostty-web's ticks.
  await page.mouse.move(left.x, left.y);
  await page.mouse.down();
  await page.mouse.move(right.x, right.y, { steps: 5 });
  await page.waitForTimeout(200);
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).not.toBe('');
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(line);
});

test('a drag over a terminal recording stays selected after the release, until a click elsewhere on the page @app', async ({ page }) => {
  const { line, left, right } = await secondRowAtEnd(page);
  const hook = playerHook(page);
  expect(await hook.selection()).toBe('');
  await page.mouse.move(left.x, left.y);
  await page.mouse.down();
  await page.mouse.move(right.x, right.y, { steps: 5 });
  await page.mouse.up();
  // The release's click has been handled by the time `up()` answers: the selection is still there.
  expect(await hook.selection()).toBe(line);
  // A click on the page outside the player clears it, as in a live terminal.
  await page.getByTestId('app-player-time').click();
  await expect.poll(() => hook.selection()).toBe('');
});
