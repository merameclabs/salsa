import { type Page, expect, test } from '@playwright/test';
import { existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { Channel, KeyAction, decodeFrames, decodeTerminal } from '../../packages/client/src/swp/index.ts';
import { hookOf, openAppShell, screenText, typeLine } from './app-helpers.ts';
import { PROMPT, gatewaySnapshot, lastLine, salsaUrl } from './helpers.ts';

// Terminal fidelity in the browser. global-setup.ts lets remote programs write the
// clipboard (`[terminal] osc52 = "allow-write"`); a blocked side effect is one that is always
// blocked. The remote helpers are in testdata/term/. In the app: the old
// page's notice line is the session's toast, and its test hook is the app's.

const TERMDATA = path.resolve('..', 'testdata', 'term');
const RECORD = path.join(TERMDATA, 'record-input.sh');

function modes(page: Page): Promise<{ mouse: number; focus: boolean; alt_scroll: boolean; releases: boolean }> {
  return hookOf(page).modes();
}

function cellCenter(page: Page, col: number, row: number): Promise<{ x: number; y: number }> {
  return hookOf(page).cellCenter(col, row);
}

/** Runs record-input.sh: sets `on`, records what the browser sends for `seconds`, resets `off`.
 * Returns the recording's file; `done()` waits for the shell to be back and reads it. */
async function record(page: Page, on: string, off: string, seconds = 3) {
  const file = path.join(mkdtempSync(path.join(tmpdir(), 'salsa-e2e-input-')), 'input.bin');
  await typeLine(page, `bash ${RECORD} '${on}' '${off}' ${seconds} ${file}`);
  await expect.poll(() => screenText(page)).toMatch(/^RECORDING-\d+$/m);
  return {
    file,
    async done(): Promise<string> {
      await expect.poll(() => screenText(page), { timeout: (seconds + 5) * 1000 }).toMatch(/^DONE-\d+$/m);
      await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
      expect(existsSync(file)).toBe(true);
      return readFileSync(file, 'latin1');
    },
  };
}

test('clicks reach a program in mouse mode', async ({ page }) => {
  await openAppShell(page);
  const rec = await record(page, '\\e[?1000h\\e[?1006h', '\\e[?1000l\\e[?1006l');
  await expect.poll(async () => (await modes(page)).mouse).toBe(2);
  // Cell (col 10, row 5), 0-based: SGR reports it 1-based.
  const { x, y } = await cellCenter(page, 10, 5);
  await page.mouse.click(x, y);
  await page.mouse.click(x, y, { button: 'right' });
  expect(await rec.done()).toBe('\x1b[<0;11;6M\x1b[<0;11;6m\x1b[<2;11;6M\x1b[<2;11;6m');
  await expect.poll(async () => (await modes(page)).mouse).toBe(0);
});

test('shift-drag selects locally in mouse mode', async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, 'echo SELECT-$((6*7))-ME');
  await expect.poll(() => screenText(page)).toMatch(/^SELECT-42-ME$/m);
  const lines = (await screenText(page)).split('\n');
  const row = lines.findIndex((l) => l === 'SELECT-42-ME');
  const rec = await record(page, '\\e[?1000h\\e[?1002h\\e[?1006h', '\\e[?1002l\\e[?1000l\\e[?1006l');
  await expect.poll(async () => (await modes(page)).mouse).toBe(3);
  const from = await cellCenter(page, 0, row);
  const to = await cellCenter(page, 8, row);
  await page.keyboard.down('Shift');
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 5 });
  await page.mouse.up();
  await page.keyboard.up('Shift');
  await expect.poll(() => hookOf(page).selection()).toContain('SELECT-42');
  // Shift's own key events reach the program (it reads raw); the mouse never does.
  expect(await rec.done()).not.toContain('\x1b[<');
});

test('wheel sends arrow keys on the alternate screen', async ({ page }) => {
  await openAppShell(page);
  const rec = await record(page, '\\e[?1049h', '\\e[?1049l');
  await expect.poll(async () => (await modes(page)).alt_scroll).toBe(true);
  const { x, y } = await cellCenter(page, 10, 5);
  const cellHeight = await page.evaluate(() => {
    const a = window.__salsaAppTest.of().cellCenter(0, 0);
    const b = window.__salsaAppTest.of().cellCenter(0, 1);
    return b.y - a.y;
  });
  await page.mouse.move(x, y);
  // Three lines down, then one up: one arrow key per line.
  await page.mouse.wheel(0, cellHeight * 3);
  await page.waitForTimeout(200);
  await page.mouse.wheel(0, -cellHeight);
  expect(await rec.done()).toBe('\x1b[B\x1b[B\x1b[B\x1b[A');
  await expect.poll(async () => (await modes(page)).alt_scroll).toBe(false);
});

test('focus changes reach a program that asks for them', async ({ page }) => {
  await openAppShell(page);
  const rec = await record(page, '\\e[?1004h', '\\e[?1004l');
  await expect.poll(async () => (await modes(page)).focus).toBe(true);
  // Focus leaves the terminal (for the session's status line), then comes back.
  await page.getByTestId('app-session-status').evaluate((el) => {
    el.tabIndex = -1;
    el.focus();
  });
  await page.waitForTimeout(200);
  await page.getByTestId('app-session-terminal').click();
  expect(await rec.done()).toBe('\x1b[O\x1b[I');
});

test('key releases reach a program in kitty mode', async ({ page }) => {
  // The page's terminal keys, from its frames (over WSS: Playwright records a WebSocket's).
  const keys: string[] = [];
  page.on('websocket', (ws) => {
    ws.on('framesent', (f) => {
      const bytes = typeof f.payload === 'string' ? new TextEncoder().encode(f.payload) : new Uint8Array(f.payload);
      for (const frame of decodeFrames(bytes)) {
        if (frame.channel !== Channel.terminal) continue;
        const m = decodeTerminal(frame.payload);
        if (m.type === 'Key') keys.push(`${m.action === KeyAction.release ? 'release' : 'press'} ${m.key}`);
      }
    });
  });
  await openAppShell(page, '?transport=wss');
  // A shell asks for no releases, and the page sends none: they would make no bytes.
  expect((await modes(page)).releases).toBe(false);
  await typeLine(page, 'echo NO-$((1+1))-RELEASES');
  await expect.poll(() => screenText(page)).toMatch(/^NO-2-RELEASES$/m);
  expect(keys).toContain('press Enter');
  expect(keys.filter((k) => k.startsWith('release'))).toEqual([]);
  const rec = await record(page, '\\e[>3u', '\\e[<u');
  await expect.poll(async () => (await modes(page)).releases).toBe(true);
  await page.getByTestId('app-session-terminal').click();
  // Flags 1 and 2: disambiguate, and report event types: a press, then its release.
  await page.keyboard.press('a');
  expect(await rec.done()).toBe('a\x1b[97;1:3u');
  expect(keys).toContain('release a');
  await expect.poll(async () => (await modes(page)).releases).toBe(false);
});

test('a blocked side effect shows a notice', async ({ page }) => {
  await openAppShell(page);
  // OSC 52 reads are always blocked, whatever the policy.
  await typeLine(page, "printf '\\e]52;c;?\\a'; echo READ-$((1+1))");
  await expect.poll(() => screenText(page)).toMatch(/^READ-2$/m);
  // The session's toast says what was blocked, and its hook has the notice's kind and action.
  const toasts = page.getByTestId('app-toast');
  await expect(toasts.filter({ hasText: 'Blocked a clipboard read' })).toBeVisible();
  await expect.poll(async () => (await hookOf(page).notices()).at(-1)).toMatchObject({ kind: 'clipboard_read', action: 'blocked' });
  // And sixel.
  await typeLine(page, "printf '\\ePq#0~~\\e\\\\'; echo SIX-$((1+1))");
  await expect(toasts.filter({ hasText: 'Blocked inline graphics (sixel)' })).toBeVisible();
  const notices = await hookOf(page).notices();
  expect(notices).toContainEqual({ kind: 'clipboard_read', action: 'blocked', count: 1, detail: 'clipboard' });
  expect(notices).toContainEqual({ kind: 'graphics', action: 'blocked', count: 1, detail: 'sixel' });
});

test('an allowed clipboard write reaches the clipboard', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: salsaUrl() });
  await openAppShell(page);
  await page.bringToFront();
  await page.getByTestId('app-session-terminal').click();
  const text = 'salsa-e2e-clipboard';
  const b64 = Buffer.from(text).toString('base64');
  await typeLine(page, `printf '\\e]52;c;${b64}\\a'; echo CLIP-$((1+1))`);
  await expect.poll(() => screenText(page)).toMatch(/^CLIP-2$/m);
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(text);
  await expect(page.getByTestId('app-toast').filter({ hasText: 'The remote program copied text to your clipboard' })).toBeVisible();
  await expect.poll(async () => (await hookOf(page).notices()).at(-1)).toMatchObject({ kind: 'clipboard_write', action: 'allowed' });
});

test("queries see the browser's theme and cell size", async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, `bash ${path.join(TERMDATA, 'query.sh')}`);
  await expect.poll(() => screenText(page)).toMatch(/^REPLIES bg=\S+ cell=\S+$/m);
  const line = (await screenText(page)).split('\n').find((l) => l.startsWith('REPLIES ')) ?? '';
  const { theme, cell_px } = await hookOf(page).appearance();
  const hex = (n: number) => n.toString(16).padStart(2, '0').repeat(2);
  const bg = theme[1]!;
  const rgb = `rgb:${hex(bg >> 16)}/${hex((bg >> 8) & 0xff)}/${hex(bg & 0xff)}`;
  expect(line).toBe(`REPLIES bg=${rgb} cell=${cell_px[1]};${cell_px[0]}`);
});

test('blinking text blinks', async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, `printf '\\e[5m%s\\e[25m %s\\n' BLINK STEADY`);
  await expect.poll(() => screenText(page)).toMatch(/^BLINK STEADY$/m);
  const row = (await screenText(page)).split('\n').indexOf('BLINK STEADY');
  // The emulator's buffer has the row before the canvas does: let a frame paint it first.
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  /** How many pixels of each word's first cell differ from the cell's corner pixel (the
   * background), sampled every 50 ms for 2 s: blinking text comes and goes, steady text stays. */
  const ink = await page.getByTestId('app-session-terminal').locator('canvas').first().evaluate(async (element, row) => {
    const canvas = element as HTMLCanvasElement;
    const hook = window.__salsaAppTest.of(canvas);
    const ctx = canvas.getContext('2d')!;
    const rect = canvas.getBoundingClientRect();
    const scale = canvas.width / rect.width;
    const count = (col: number) => {
      const centre = hook.cellCenter(col, row);
      const x0 = Math.round((centre.x - rect.left) * scale);
      const y0 = Math.round((centre.y - rect.top) * scale);
      const box = ctx.getImageData(x0 - 3 * scale, y0 - 5 * scale, 6 * scale, 10 * scale).data;
      const bg = ctx.getImageData(x0 - 4 * scale, y0 - 8 * scale, 1, 1).data;
      let n = 0;
      for (let i = 0; i < box.length; i += 4) {
        if (box[i] !== bg[0] || box[i + 1] !== bg[1] || box[i + 2] !== bg[2]) n += 1;
      }
      return n;
    };
    const samples: { blink: number; steady: number }[] = [];
    for (let i = 0; i < 40; i++) {
      samples.push({ blink: count(0), steady: count(6) });
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return samples;
  }, row);
  expect(ink.some((s) => s.blink > 0)).toBe(true);
  expect(ink.some((s) => s.blink === 0)).toBe(true);
  expect(ink.every((s) => s.steady > 0)).toBe(true);
});

test("vttest's mouse tracking marks the clicked cell", async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, 'vttest -u 24x80.80');
  await expect.poll(() => screenText(page)).toContain('Enter choice number (0 - 12)');
  // Menu 11 (non-VT100) → 8 (xterm) → 5 (mouse features) → 4 (normal mouse tracking).
  for (const [choice, next] of [
    ['11', 'Enter choice number'],
    ['8', 'Enter choice number'],
    ['5', 'XTERM mouse features'],
    ['4', 'Normal Mouse Tracking'],
  ] as const) {
    await page.keyboard.type(choice);
    await page.keyboard.press('Enter');
    await expect.poll(() => screenText(page)).toContain(next);
  }
  await expect.poll(() => modes(page)).toMatchObject({ mouse: 2 });
  const { x, y } = await cellCenter(page, 40, 12);
  await page.mouse.click(x, y);
  // vttest reports the cell as (row,col), 1-based, and writes the button number there.
  await expect.poll(() => screenText(page)).toContain('(13,41) button 1');
  expect((await screenText(page)).split('\n')[12]?.[40]).toBe('1');
  await page.keyboard.press('q');
  await expect.poll(() => screenText(page)).toContain('Push <RETURN>');
  await page.keyboard.press('Enter');
  for (const menu of ['Menu 11.8.5:', 'Menu 11.8:', 'Menu 11:', 'Enter choice number (0 - 12)']) {
    await expect.poll(() => screenText(page)).toContain(menu);
    await page.keyboard.type('0');
    await page.keyboard.press('Enter');
  }
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
});

test('vttest screens match the gateway in the browser', async ({ page }) => {
  test.setTimeout(240_000);
  await openAppShell(page);
  const id = (await hookOf(page).state())?.session ?? '';
  const gateway = () => gatewaySnapshot(page, id);
  const browser = () => hookOf(page).terminalSnapshot();
  /** Waits until no diff has arrived for 400 ms. */
  const quiet = async () => {
    let last = -1;
    await expect
      .poll(
        async () => {
          const { diffs } = await hookOf(page).stats();
          const still = diffs === last;
          last = diffs;
          return still;
        },
        { intervals: [400], timeout: 10_000 },
      )
      .toBe(true);
  };
  const type = async (keys: string) => {
    await page.keyboard.type(keys);
    await page.keyboard.press('Enter');
  };
  await typeLine(page, 'vttest -u 24x80.80');
  await expect.poll(() => screenText(page)).toContain('Enter choice number (0 - 12)');
  let screens = 0;
  for (const [menu, count] of [
    ['1', 6],
    ['8', 14],
  ] as const) {
    await quiet();
    await type(menu);
    for (let i = 1; i <= count; i++) {
      // After Enter the old screen still says "Push <RETURN>": wait for quiet first.
      await quiet();
      await expect.poll(async () => (await gateway()).lines.join('\n')).toContain('Push <RETURN>');
      await quiet();
      await expect
        .poll(async () => JSON.stringify((await browser()).lines) === JSON.stringify((await gateway()).lines), {
          message: `menu ${menu}, screen ${i}`,
        })
        .toBe(true);
      screens += 1;
      await page.keyboard.press('Enter');
    }
    await quiet();
    await expect.poll(() => screenText(page)).toContain('Enter choice number (0 - 12)');
  }
  expect(screens).toBe(20);
  await type('0');
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
});
