import { type Page, expect, test } from '@playwright/test';
import path from 'node:path';

import { confirmFirst, hookOf, joinUrl, notWaiting, openAppShell, screenText, srttAbove, t3Keys, typeLine, typeahead } from './app-helpers.ts';
import { PROMPT } from './helpers.ts';

// Typeahead in the page. Each test opens the page with 100 ms
// of injected latency and waits for the SRTT to pass 80 ms, unless it says otherwise. Before
// typing anything it expects to be predicted, it waits until typeahead isn't waiting for an ack.
// In the app, which takes the old page's `?dev_latency_ms=`, through its hook.

const TERMDATA = path.resolve('..', 'testdata', 'term');

/** Opens dev-ssh at `query`, waits for the prompt and, with latency, for the SRTT. */
async function openAt(page: Page, query: string, srtt = 80): Promise<void> {
  await openAppShell(page, query);
  if (srtt > 0) await srttAbove(page, srtt);
  await page.getByTestId('app-session-terminal').click();
}

/** The row (0-based) of the last line starting with `prefix`. */
async function rowOf(page: Page, prefix: string): Promise<number> {
  const lines = (await screenText(page)).split('\n');
  return lines.findLastIndex((l) => l.startsWith(prefix));
}

/** How many of the typeahead overlay's pixels are drawn on. */
function overlayInk(page: Page): Promise<number> {
  return page.getByTestId('typeahead-overlay').evaluate((c: HTMLCanvasElement) => {
    if (c.width === 0 || c.height === 0) return 0;
    const data = c.getContext('2d')!.getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 3; i < data.length; i += 4) if (data[i] !== 0) n += 1;
    return n;
  });
}

test('typeahead shows predictions underlined before the echo', async ({ page }) => {
  await openAt(page, '?dev_latency_ms=100');
  await confirmFirst(page, 'e');
  const row = await rowOf(page, PROMPT);
  const col = `${PROMPT} e`.length;
  await page.keyboard.type('cho');
  const t = await typeahead(page);
  expect(t.underline).toBe(true);
  expect(t.predictions.map((p) => [p.col, p.row, p.text, p.shown])).toEqual([
    [col, row, 'c', true],
    [col + 1, row, 'h', true],
    [col + 2, row, 'o', true],
  ]);
  expect(await screenText(page)).not.toContain('echo');
});

test('typeahead predictions give way to the confirmed echo', async ({ page }) => {
  await openAt(page, '?dev_latency_ms=100');
  await confirmFirst(page, 'e');
  await page.keyboard.type('cho');
  await expect
    .poll(async () => {
      const t = await typeahead(page);
      return t.predictions.length === 0 && (await screenText(page)).split('\n').includes(`${PROMPT} echo`);
    })
    .toBe(true);
  const t = await typeahead(page);
  expect(t.stats.confirmed).toBeGreaterThanOrEqual(4);
  expect(t.stats.mispredicted).toBe(0);
  const keys = await t3Keys(page);
  expect(keys.length).toBeGreaterThanOrEqual(4);
  for (const k of keys) {
    expect(k.echo_ms, `key ${k.seq}`).toBeDefined();
    expect(k.echo_ms! - k.key_ms, `key ${k.seq}`).toBeGreaterThanOrEqual(100);
  }
});

test('typeahead rolls back a misprediction', async ({ page }) => {
  await openAt(page, '?dev_latency_ms=100');
  await typeLine(page, `bash ${path.join(TERMDATA, 'upper-after-3.sh')}`);
  await expect.poll(async () => (await screenText(page)).split('\n').some((l) => l === 'ready>')).toBe(true);
  await notWaiting(page);
  await page.keyboard.type('abc');
  await expect
    .poll(async () => {
      const t = await typeahead(page);
      return t.stats.confirmed >= 3 && t.predictions.length === 0;
    })
    .toBe(true);
  await page.keyboard.type('d');
  expect((await typeahead(page)).predictions.map((p) => [p.text, p.shown])).toEqual([['d', true]]);
  await expect.poll(async () => (await typeahead(page)).stats.mispredicted).toBe(1);
  expect((await typeahead(page)).predictions).toEqual([]);
  await expect.poll(async () => (await screenText(page)).split('\n')).toContain('ready> abcD');
  await page.keyboard.press('Enter');
});

test('typeahead never shows a no-echo password', async ({ page }) => {
  await openAt(page, '?dev_latency_ms=100');
  await typeLine(page, `read -rs -p 'Password: ' pw; echo "got \${#pw}"`);
  await expect.poll(() => screenText(page)).toMatch(/^Password: ?$/m);
  await notWaiting(page);
  const shownBefore = (await typeahead(page)).stats.shown;
  for (const ch of 'hunter2') {
    await page.keyboard.type(ch);
    const t = await typeahead(page);
    expect(t.predictions.filter((p) => p.shown)).toEqual([]);
    expect(t.stats.shown).toBe(shownBefore);
    await page.waitForTimeout(30);
  }
  await page.keyboard.press('Enter');
  // read -s echoes no newline: the answer follows the prompt.
  await expect.poll(() => screenText(page)).toMatch(/got 7$/m);
  const t = await typeahead(page);
  expect(t.stats.shown).toBe(shownBefore);
  expect(t.stats.mispredicted).toBe(0);
});

test('typeahead shows a near link\'s keys before their echo, not underlined', async ({ page }) => {
  // 20 ms: under Mosh's trigger for a native terminal, and over a frame of a page's.
  await openAt(page, '?dev_latency_ms=20', 16);
  await confirmFirst(page, 'e');
  const before = (await typeahead(page)).stats;
  await page.keyboard.type('cho', { delay: 100 });
  // Each was drawn in its keydown handler (the echo is back before the page can be asked).
  await expect.poll(async () => (await typeahead(page)).stats.confirmed).toBe(before.confirmed + 3);
  const t = await typeahead(page);
  expect(t.enabled).toBe(true);
  expect(t.underline).toBe(false);
  expect(t.stats.shown).toBe(before.shown + 3);
  expect(t.stats.mispredicted).toBe(0);
  expect((await screenText(page)).split('\n')).toContain(`${PROMPT} echo`);
  const keys = (await t3Keys(page)).slice(-3);
  for (const k of keys) {
    expect(k.shown_ms, `key ${k.seq}`).toBeDefined();
    expect(k.echo_ms, `key ${k.seq}`).toBeDefined();
    expect(k.shown_ms! - k.key_ms, `key ${k.seq}: drawn in the key's own task`).toBeLessThan(k.echo_ms! - k.key_ms);
    expect(k.echo_ms! - k.key_ms, `key ${k.seq}`).toBeGreaterThanOrEqual(20);
    // The echo changed no pixel under the overlay: no frame was asked for it, and T3 has it on
    // the screen as it came.
    expect(k.echo_frame_ms, `key ${k.seq}`).toBe(k.echo_ms);
  }
  // The frame that draws the terminal with the echoes, and the overlay without them, comes
  // with nothing else to ask for it.
  await expect.poll(() => overlayInk(page)).toBe(0);
});

test('typeahead never shows a no-echo password on a near link', async ({ page }) => {
  await openAt(page, '?dev_latency_ms=20', 16);
  // The epoch before the prompt is a confirmed one: what is typed after it must not be shown.
  await confirmFirst(page, 'x');
  await page.keyboard.press('Control+U');
  await typeLine(page, `read -rs -p 'Password: ' pw; echo "got \${#pw}"`);
  await expect.poll(() => screenText(page)).toMatch(/^Password: ?$/m);
  await notWaiting(page);
  const shownBefore = (await typeahead(page)).stats.shown;
  for (const ch of 'hunter2') {
    await page.keyboard.type(ch);
    const t = await typeahead(page);
    expect(t.predictions.filter((p) => p.shown)).toEqual([]);
    expect(t.stats.shown).toBe(shownBefore);
    await page.waitForTimeout(30);
  }
  // The held ack gives the unechoed predictions up, unseen.
  await expect.poll(async () => (await typeahead(page)).predictions.length).toBe(0);
  await page.keyboard.press('Enter');
  await expect.poll(() => screenText(page)).toMatch(/got 7$/m);
  const t = await typeahead(page);
  expect(t.stats.shown).toBe(shownBefore);
  expect(t.stats.mispredicted).toBe(0);
});

test('typeahead stays off on a short round trip and for viewers', async ({ page, browser }) => {
  await openAt(page, '', 0);
  await expect.poll(async () => (await typeahead(page)).srtt_ms).not.toBeNull();
  await notWaiting(page);
  for (const ch of 'echo quick') {
    await page.keyboard.type(ch);
    const t = await typeahead(page);
    expect(t.enabled).toBe(false);
    expect(t.predictions.filter((p) => p.shown)).toEqual([]);
  }
  await page.keyboard.press('Enter');
  await expect.poll(() => screenText(page)).toMatch(/^quick$/m);
  expect((await typeahead(page)).stats.shown).toBe(0);

  // A viewer, even at 100 ms, never predicts.
  const id = (await hookOf(page).state())?.session ?? '';
  const viewer = await browser.newPage();
  await viewer.goto(joinUrl(id, '&dev_latency_ms=100'));
  await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
  expect((await hookOf(viewer).state())?.role).toBe('viewer');
  await srttAbove(viewer, 80);
  await viewer.getByTestId('app-session-terminal').click();
  await viewer.keyboard.type('ls');
  const t = await typeahead(viewer);
  expect(t.enabled).toBe(false);
  expect(t.predictions).toEqual([]);
  await viewer.close();
});
