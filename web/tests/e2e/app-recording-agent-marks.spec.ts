// What an agent drew on the desktop is in its recording, on the `--dev`
// server: the dev agent opens a desktop over MCP, circles part of it and leaves a note beside it,
// then clears them, and closes the session. The recording's page plays them over the picture as
// the watching tab drew them, where they are on the desktop, from their time to their clear: on a
// seek ahead, a seek backwards into them, and played through; its calls and marks list beside the
// player shows each, a seek; and a mark's X hides it on this view alone.

import { randomBytes } from 'node:crypto';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { Kind, RecordsReader } from '../../packages/client/src/records.ts';

import { appUrl, playerHook } from './app-helpers.ts';
import { agentRecording, recordingState } from './app-recordings-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { playerView } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

test.use({ viewport: { width: 1400, height: 1100 } });

const PLAYER = 'app-player-element';
const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };
/** The circle around a "button" and the note beside it, in the desktop's pixels. */
const CIRCLE = { x: 300, y: 200, width: 160, height: 60 };
const NOTE = { x: 480, y: 220 };
const WORDS = 'Click <b>Sign in</b>, then type your code';

let desktop: Desktop | undefined;
let handle: string | undefined;
test.afterEach(async ({ page }) => {
  if (handle !== undefined) await devMcp(page, 'session_close', { handle }).catch(() => {});
  await desktop?.done();
  desktop = undefined;
  handle = undefined;
});

/** Sets the seek bar to `ms`, as a drag does, and waits until the seek is over. */
async function seekTo(page: Page, ms: number): Promise<void> {
  await page.getByTestId('app-player-seek').evaluate((e: HTMLInputElement, value) => {
    e.value = String(value);
    e.dispatchEvent(new Event('input', { bubbles: true }));
  }, ms);
  await expect.poll(async () => (await playerView(page)).state, { timeout: 30_000 }).toMatch(/^(paused|ended)$/);
  expect((await playerView(page)).position_ms).toBe(ms);
}

/** The times (µs) of the recording's `event` records named `name`. */
async function eventTimes(page: Page, id: string, name: string): Promise<number[]> {
  const response = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/records`, { headers: SAME_ORIGIN });
  expect(response.status()).toBe(200);
  const reader = new RecordsReader();
  reader.push(new Uint8Array(await response.body()));
  reader.finish();
  return reader
    .take()
    .filter((r) => r.kind === Kind.event && (JSON.parse(new TextDecoder().decode(r.payload)) as { event?: string }).event === name)
    .map((r) => r.t_us);
}

/** Expects the circle, and the note's point, where they are on the desktop as the player shows it. */
async function placed(player: Locator, width: number): Promise<void> {
  const canvas = player.locator('[data-testid=desktop-canvas]:not([hidden]), [data-testid=desktop-gl]:not([hidden])');
  await expect
    .poll(async () => {
      const c = (await canvas.boundingBox())!;
      const k = c.width / width;
      const circle = await player.locator('[data-testid="agent-mark"][data-kind="circle"]').boundingBox();
      const note = await player.locator('[data-testid="agent-mark"][data-kind="note"]').boundingBox();
      if (circle === null || note === null) return 'not shown';
      const near = (a: number, b: number) => Math.abs(a - b) <= 2;
      const ok =
        near(circle.x, c.x + CIRCLE.x * k) &&
        near(circle.y, c.y + CIRCLE.y * k) &&
        near(circle.width, CIRCLE.width * k) &&
        near(circle.height, CIRCLE.height * k) &&
        near(note.x, c.x + NOTE.x * k) &&
        near(note.y, c.y + NOTE.y * k);
      return ok ? 'placed' : JSON.stringify({ circle, note, canvas: c });
    })
    .toBe('placed');
}

test("a recorded agent desktop session plays the agent's circle and note from their time to their clear, seeks backwards included @app", async ({ page }) => {
  test.setTimeout(150_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const opened = await devMcp(page, 'session_open', { target: desktop.target, open_key: `rec-marks-${randomBytes(4).toString('hex')}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  const id = agentRecording(handle);
  expect((await devMcp(page, 'observe', { handle })).isError).toBe(false);
  // A while of the desktop alone, then the circle and the note for a while, then the clear.
  await page.waitForTimeout(1500);
  const drawn = await devMcp(page, 'annotate', {
    handle,
    space: 'screen',
    ttl_ms: 120_000,
    marks: [
      { type: 'circle', rect: CIRCLE, label: 'Sign in' },
      { type: 'note', at: NOTE, text: WORDS },
    ],
  });
  expect(drawn.isError, JSON.stringify(drawn.sc)).toBe(false);
  expect(drawn.sc['ids']).toEqual([1, 2]);
  await page.waitForTimeout(2500);
  expect((await devMcp(page, 'annotate', { handle, clear: true })).isError).toBe(false);
  await page.waitForTimeout(1500);
  expect((await devMcp(page, 'session_close', { handle })).isError).toBe(false);
  handle = undefined;
  await recordingState(page, id, 'complete');

  // The recording keeps both marks, and their end: the clear.
  const marked = await eventTimes(page, id, 'mark');
  expect(marked).toHaveLength(2);
  const [cleared] = await eventTimes(page, id, 'mark_ended');
  const shownFrom = Math.ceil(marked[1]! / 1000);
  const clearedAt = Math.ceil(cleared! / 1000);
  expect(clearedAt - shownFrom).toBeGreaterThan(1500);

  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const player = page.getByTestId(PLAYER);
  const marks = player.getByTestId('agent-mark');
  // At the start: none.
  expect((await playerView(page)).marks).toEqual([]);
  await expect(marks).toHaveCount(0);

  // A seek ahead into them: both, where they are on the desktop, as the agent's words.
  const middle = Math.round((shownFrom + clearedAt) / 2);
  await seekTo(page, middle);
  expect((await playerView(page)).marks).toEqual([1, 2]);
  await expect(marks).toHaveCount(2);
  const width = ((await playerHook(page).desktopStats()) as { surface: [number, number] }).surface[0];
  await placed(player, width);
  const note = player.locator('[data-testid="agent-mark"][data-kind="note"]');
  await expect(note.locator('.mark-text')).toHaveText(WORDS);
  await expect(note.locator('.mark-words-label')).toHaveText("In the agent's words");
  await expect(note.locator('b')).toHaveCount(0);
  await expect(player.locator('[data-testid="agent-mark"][data-kind="circle"]')).toContainText('Sign in');

  // After the clear: none, on in the same stream and at the end.
  for (const ms of [clearedAt + 200, (await playerView(page)).duration_ms]) {
    await seekTo(page, ms);
    expect((await playerView(page)).marks, `at ${ms} ms`).toEqual([]);
    await expect(marks).toHaveCount(0);
  }
  // A seek backwards into them: both again, where they were.
  await seekTo(page, shownFrom + 100);
  expect((await playerView(page)).marks).toEqual([1, 2]);
  await expect(marks).toHaveCount(2);
  await placed(player, width);
  // A seek backwards before them: none.
  await seekTo(page, Math.max(0, Math.floor(marked[0]! / 1000) - 500));
  expect((await playerView(page)).marks).toEqual([]);
  await expect(marks).toHaveCount(0);

  // Played through from there: they show as the position passes their time, and go at the clear.
  await page.getByTestId('app-player-toggle').click();
  await expect(marks).toHaveCount(2, { timeout: 10_000 });
  await expect(marks).toHaveCount(0, { timeout: 10_000 });
  expect((await playerView(page)).position_ms).toBeGreaterThanOrEqual(clearedAt - 100);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await expect(marks).toHaveCount(0);

  // The position has a tick where the calls and marks are, each reached at the end.
  const ticks = page.getByTestId('app-player-tick');
  expect(await ticks.count()).toBeGreaterThan(0);
  expect(await ticks.count()).toBeLessThanOrEqual(await page.getByTestId('app-recording-call').count());
  await expect(page.locator('[data-testid="app-player-tick"]:not([data-reached])')).toHaveCount(0);

  // Beside the player, each mark is listed at its time, a seek to it.
  const row = page.getByTestId('app-recording-call').filter({ hasText: "the agent's circle: Sign in" });
  await expect(row).toHaveCount(1);
  // At the first ms it is shown at: a seek there shows it.
  expect(Number(await row.getAttribute('data-t-ms'))).toBe(Math.ceil(marked[0]! / 1000));
  await expect(page.getByTestId('app-recording-call').filter({ hasText: "the agent's note: Click <b>Sign in</b>, then type your cod…" })).toHaveCount(1);
  await page.getByTestId('app-recording-call').filter({ hasText: "the agent's note" }).getByRole('button').click();
  await expect.poll(async () => (await playerView(page)).marks).toEqual([1, 2]);
  await expect(marks).toHaveCount(2);

  // A person's X hides a mark on this view; the focus goes to the other's X, not the page's body.
  await player.getByRole('button', { name: "Dismiss the agent's mark: Sign in" }).click();
  await expect(marks).toHaveCount(1);
  await expect
    .poll(() => page.evaluate(() => document.activeElement?.shadowRoot?.activeElement?.getAttribute('aria-label') ?? document.activeElement?.tagName))
    .toMatch(/^Dismiss the agent's mark: Click/);
});
