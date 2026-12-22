import { type Page, expect, test } from '@playwright/test';
import { writeFileSync } from 'node:fs';

import type { T3Key } from './hook-types.ts';
import { confirmFirst, openAppShell, screenText, srttAbove, t3Keys, typeLine, typeahead } from './app-helpers.ts';
import { PROMPT, lastLine } from './helpers.ts';

// The browser's share of S4's evidence. These tests assert
// behaviour only; the gate's `browser` measurement holds the limits. In the app,
// which takes the old page's `?dev_latency_ms=`, through its hook.

/** Nearest-rank percentiles, rounded to 0.1 ms. */
function summary(samples: number[]): { p50: number; p95: number; max: number; n: number } {
  const s = [...samples].sort((a, b) => a - b);
  const rank = (p: number) => s[Math.min(s.length, Math.max(1, Math.ceil((s.length * p) / 100))) - 1] ?? 0;
  const r = (x: number) => Math.round(x * 10) / 10;
  return { p50: r(rank(50)), p95: r(rank(95)), max: r(s.at(-1) ?? 0), n: s.length };
}

/**
 * One round at the prompt: `x`, confirmed; 30 characters 25 ms apart, all confirmed; then
 * Ctrl-U back to the bare prompt.
 */
async function round(page: Page): Promise<void> {
  const confirmed = await confirmFirst(page, 'x');
  await page.keyboard.type('abcdefghijklmnopqrstuvwxyz0123', { delay: 25 });
  // Where the round stood at the last try, for the failure's message.
  let seen = '';
  await expect
    .poll(
      async () => {
        const t = await typeahead(page);
        seen = `confirmed ${t.stats.confirmed - confirmed} of 31, predictions ${t.predictions.length}, line ${JSON.stringify(lastLine(await screenText(page)))}`;
        return t.stats.confirmed >= confirmed + 31 && t.predictions.length === 0;
      },
      { message: 'the round is confirmed, with no prediction left' },
    )
    .toBe(true)
    .catch((e: unknown) => {
      throw new Error(`${String(e)}\nthe round's last state: ${seen}`);
    });
  await page.keyboard.press('Control+U');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
}

/**
 * The same round with no injected latency, where keys go without a number (typeahead numbers none
 * below 20 ms of round trip) and nothing is predicted: each step waits for the echo on the screen,
 * and T3 times each key's from it (echo-watch.ts).
 */
async function echoRound(page: Page): Promise<void> {
  const line = async () => lastLine(await screenText(page));
  await page.keyboard.type('x');
  await expect.poll(line).toBe(`${PROMPT} x`);
  await page.keyboard.type('abcdefghijklmnopqrstuvwxyz0123', { delay: 25 });
  await expect.poll(line).toBe(`${PROMPT} xabcdefghijklmnopqrstuvwxyz0123`);
  await page.keyboard.press('Control+U');
  await expect.poll(line).toBe(PROMPT);
}

test('measures echo and predicted echo in the browser @t3', async ({ page }) => {
  test.setTimeout(300_000);
  // Predicted echo, at 100 ms of injected latency.
  await openAppShell(page, '?dev_latency_ms=100');
  await srttAbove(page, 80);
  await page.getByTestId('app-session-terminal').click();
  while ((await typeahead(page)).stats.shown < 200) await round(page);
  const shownKeys = (await t3Keys(page)).filter((k) => k.shown_ms !== undefined && k.frame_ms !== undefined);
  const { mispredicted, shown } = (await typeahead(page)).stats;

  // On-screen echo with no injected latency, where predictions aren't shown.
  await openAppShell(page);
  await page.getByTestId('app-session-terminal').click();
  let echoed: T3Key[] = [];
  while (echoed.length < 100) {
    await echoRound(page);
    echoed = (await t3Keys(page)).filter((k) => k.echo_frame_ms !== undefined);
  }
  expect((await typeahead(page)).stats.shown).toBe(0);

  const result = {
    predicted_echo_ms: summary(shownKeys.map((k) => k.frame_ms! - k.key_ms)),
    predicted_echo_frames_max: Math.max(...shownKeys.map((k) => k.frames ?? 0)),
    echo_onscreen_ms: summary(echoed.map((k) => k.echo_frame_ms! - k.key_ms)),
    mispredicted,
    shown,
  };
  const out = process.env['SALSA_T3_OUT'];
  if (out) writeFileSync(out, JSON.stringify(result));
  expect(result.predicted_echo_ms.n).toBeGreaterThanOrEqual(200);
  expect(result.echo_onscreen_ms.n).toBeGreaterThanOrEqual(100);
});

test('measures main-thread long tasks with screen-reader mode on @sr-perf', async ({ page }) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => {
    const tasks: number[] = [];
    (window as unknown as { __longTasks: number[] }).__longTasks = tasks;
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) tasks.push(entry.duration);
    }).observe({ type: 'longtask', buffered: true });
  });
  await openAppShell(page);
  // Screen-reader mode on, from the session menu, before the flood.
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-screen-reader').click();
  await expect(page.getByTestId('app-session-terminal')).toHaveAttribute('screen-reader', '');
  await page.evaluate(() => {
    (window as unknown as { __longTasks: number[] }).__longTasks.length = 0;
  });
  await typeLine(page, 'yes');
  await expect.poll(() => screenText(page)).toMatch(/^y\ny\ny\ny$/m);
  await page.waitForTimeout(5000);
  const tasks = await page.evaluate(() => [...(window as unknown as { __longTasks: number[] }).__longTasks]);
  await page.keyboard.press('Control+C');
  await expect.poll(async () => lastLine(await screenText(page)), { timeout: 2000 }).toBe(PROMPT);
  // The mode kept up: the mirror lists the rows, and the live region announced the flood.
  await expect(page.getByTestId('sr-rows').getByRole('listitem')).not.toHaveCount(0);
  const live = await page.getByTestId('sr-live').locator('p').allTextContents();
  expect(live.length).toBeGreaterThan(0);
  expect(live.every((p) => p.length <= 2000)).toBe(true);
  const result = { sr_longest_task_ms: Math.round(Math.max(0, ...tasks) * 10) / 10, sr_long_tasks: tasks.length };
  const out = process.env['SALSA_SR_PERF_OUT'];
  if (out) writeFileSync(out, JSON.stringify(result));
});
