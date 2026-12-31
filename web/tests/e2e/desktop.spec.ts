import { type ChildProcess, spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, copiedJoinLink, hookOf } from './app-helpers.ts';
import {
  clickXterm,
  closeRecorded,
  desktopDrawn,
  desktopElement,
  desktopPoint,
  desktopStats,
  openDesktop,
  pixelsEqualXwd,
  sessionId,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, keyEvents, pointerAt, presses, startXev, x11, xEnv } from './desktop-helpers.ts';

// VNC desktops: a `vnc` target opens as a desktop in the app, whose pixels equal the X
// server's, and whose pointer and keys reach it. They open over rects, `?egress=rects`:
// the lossless stream these tests compare pixel for pixel. Each test has its own testenv (an X server with
// an xterm, and x11vnc) and its own target, so parallel runs never see each other's screens.

// The 1024 × 768 desktop below the app's banner and the session's bar, whole in the viewport.
test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test("a vnc target opens as a desktop whose pixels equal the X server's screenshot", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target, 'rects');
  expect((await desktopStats(page)).surface).toEqual([1024, 768]);
  await pixelsEqualXwd(page, desktop.vnc);
  expect((await desktopStats(page)).cursor).not.toBeNull();
  // The X server's cursor, as the canvas's CSS cursor.
  await expect
    .poll(() => desktopElement(page).getByTestId('desktop-canvas').evaluate((el) => getComputedStyle(el).cursor))
    .toMatch(/^url\(/);
  // No terminal is shown, and the canvas has the surface's size in CSS pixels.
  await expect(page.getByTestId('app-session-terminal')).toBeHidden();
  const box = await desktopElement(page).getByTestId('desktop-canvas').boundingBox();
  expect([box?.width, box?.height]).toEqual([1024, 768]);
});

test('pointer moves, buttons and the wheel reach the X server at their position', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  const p = await desktopPoint(page, 300, 200);
  await page.mouse.move(p.x, p.y);
  await expect.poll(() => pointerAt(v), { timeout: 2000 }).toEqual({ x: 300, y: 200 });

  // Clicks on the root window, outside the xterm, as xev sees them.
  const xev: ChildProcess = spawn('xev', ['-root', '-event', 'button'], { env: xEnv(v.display) });
  let out = '';
  xev.stdout!.on('data', (d: Buffer) => {
    out += d.toString();
  });
  try {
    const at = await desktopPoint(page, 900, 700);
    // xev has no ready signal: click until its first line appears. Elsewhere than `at`, which
    // `presses` counts: a warm-up click still on its way when the poll ends would count too.
    const warm = await desktopPoint(page, 850, 650);
    await expect
      .poll(
        async () => {
          await page.mouse.click(warm.x, warm.y);
          return out.includes('ButtonPress');
        },
        { timeout: 5000 },
      )
      .toBe(true);
    const before = presses(out).length;
    await page.mouse.click(at.x, at.y);
    await page.mouse.click(at.x, at.y, { button: 'right' });
    await page.mouse.click(at.x, at.y, { button: 'middle' });
    await page.mouse.wheel(0, 50);
    await expect.poll(() => presses(out).slice(before), { timeout: 3000 }).toEqual([1, 3, 2, 5]);
  } finally {
    xev.kill();
  }
});

test("typing reaches the desktop's shell, and keys held when the page loses focus are released", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  await clickXterm(page);
  await page.keyboard.type('echo Typed-In-Salsa > typed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'typed.txt', 'Typed-In-Salsa');

  // Shift held as the desktop's text field loses focus (the keys are its): the page
  // releases it, so the X server's Shift is up. That takes a moment to get there, which xev says,
  // in a window at the screen's lower right: text typed before it would come in capitals.
  const xev = startXev(v, ['-geometry', '300x200+650+450', '-event', 'keyboard']);
  try {
    const shift = () => keyEvents(xev.out()).filter((e) => e.endsWith(' Shift_L'));
    const over = await desktopPoint(page, 800, 550);
    await page.mouse.click(over.x, over.y);
    // xev has no ready signal: Ctrl is pressed until its first line appears.
    await expect
      .poll(async () => (await page.keyboard.press('Control'), keyEvents(xev.out()).length), { timeout: 5000 })
      .toBeGreaterThan(0);
    await page.keyboard.down('Shift');
    await expect.poll(shift, { timeout: 3000 }).toEqual(['press Shift_L']);
    await desktopElement(page).getByTestId('desktop-input').evaluate((el) => el.blur());
    await expect.poll(shift, { timeout: 3000 }).toEqual(['press Shift_L', 'release Shift_L']);
    await page.keyboard.up('Shift');
  } finally {
    xev.child.kill();
  }
  // Keys go to the window under the X server's pointer: the xterm again.
  x11(v, 'xdotool', ['mousemove', '200', '100']);
  x11(v, 'xdotool', ['type', 'echo held-check > held.txt']);
  x11(v, 'xdotool', ['key', 'Return']);
  await fileHolds(v, 'held.txt', 'held-check');
});

// What a program gets, as xev names it, for a person's keys and an embedder's `sendKeys`. x11vnc lifts
// Shift for a Tab it is sent, and both servers for a small letter.
for (const [server, args] of [['x11vnc', []], ['TigerVNC', ['--server', 'tigervnc']]] as const) {
  test(`a shifted Tab and a shortcut's letter keep their Shift on ${server}`, async ({ page }) => {
    desktop = await desktopFor(env('SALSA_E2E_STATE'), [...args]);
    const { vnc } = desktop;
    const xev = spawn('stdbuf', ['-oL', 'xev', '-event', 'keyboard'], { env: xEnv(vnc.display) });
    let out = '';
    xev.stdout.on('data', (d: Buffer) => {
      out += d.toString();
    });
    try {
      await openDesktop(page, desktop.target, 'rects');
      // xev has the X server's own word that the keys are its, wherever the pointer is. That a click
      // lands where it was aimed after TigerVNC took the page's size isn't tried here.
      const id = () => Number(/Outer window is (0x\w+)/.exec(out)?.[1] ?? 0);
      await expect
        .poll(
          () => {
            if (id() === 0) return false;
            x11(vnc, 'xdotool', ['windowfocus', String(id())], true);
            return Number(x11(vnc, 'xdotool', ['getwindowfocus', '-f'], true).toString()) === id();
          },
          { message: 'xev has the focus', timeout: 10_000 },
        )
        .toBe(true);
      await desktopElement(page).getByTestId('desktop-input').focus();
      // One key, once: keys come in the order they were sent, so after it only those below count.
      await page.keyboard.press('y');
      await expect.poll(() => keyEvents(out), { message: 'the first key', timeout: 10_000 }).toEqual(['press y', 'release y']);
      const send = (chord: string) =>
        page.evaluate((c) => {
          const all = [...document.querySelectorAll('*')] as unknown as { sendKeys?(chord: string): void }[];
          all.find((e) => typeof e.sendKeys === 'function')!.sendKeys!(c);
        }, chord);
      // xev's state: 1 is Shift, 4 Control.
      const keys: [string, () => Promise<unknown>, string][] = [
        ['Tab', () => page.keyboard.press('Tab'), '0x0 Tab'],
        ['Shift+Tab', () => page.keyboard.press('Shift+Tab'), '0x1 ISO_Left_Tab'],
        ['Ctrl+Shift+Tab', () => page.keyboard.press('Control+Shift+Tab'), '0x5 ISO_Left_Tab'],
        ['Ctrl+Shift+S', () => page.keyboard.press('Control+Shift+KeyS'), '0x5 S'],
        // As a browser names it with Caps Lock on.
        ['Ctrl+Shift+S, Caps Lock on', () => page.keyboard.press('Control+Shift+s'), '0x5 S'],
        ['sendKeys Shift+Tab', () => send('Shift+Tab'), '0x1 ISO_Left_Tab'],
        ['sendKeys Ctrl+Shift+s', () => send('Ctrl+Shift+s'), '0x5 S'],
        ['sendKeys Shift+s', () => send('Shift+s'), '0x1 S'],
        ['sendKeys Ctrl+s', () => send('Ctrl+s'), '0x4 s'],
      ];
      for (const [name, act, want] of keys) {
        const from = out.length;
        await act();
        await expect
          .poll(
            () =>
              out
                .slice(from)
                .split(/\n\s*\n/)
                .filter((b) => b.includes('KeyPress'))
                .map((b) => /state (0x\w+), [^\n]*keysym \w+, (\S+)\)/.exec(b)?.slice(1).join(' ') ?? '')
                .filter((b) => !/ (Shift|Control)_L$/.test(b)),
            { message: name, timeout: 5000 },
          )
          .toEqual([want]);
      }
    } finally {
      xev.kill();
    }
  });
}

test("the desktop follows the server's resize", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  // xrandr may print a BadValue error and still resize: the size is what counts.
  x11(v, 'xrandr', ['--fb', '800x600'], true);
  await expect.poll(async () => (await desktopStats(page)).surface, { timeout: 5000 }).toEqual([800, 600]);
  await pixelsEqualXwd(page, v);
  x11(v, 'xrandr', ['--fb', '1024x768'], true);
  await expect.poll(async () => (await desktopStats(page)).surface, { timeout: 5000 }).toEqual([1024, 768]);
  await pixelsEqualXwd(page, v);
});

test('a dropped connection resumes and repaints the desktop', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  const epoch = (await desktopStats(page)).epoch;
  await hookOf(page).dropConnection();
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout: 10_000 });
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 10_000 }).toBeGreaterThan(epoch);
  await pixelsEqualXwd(page, v);
  await clickXterm(page);
  await page.keyboard.type('echo resumed > resumed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'resumed.txt', 'resumed');
});

test("a viewer who joins sees the desktop and can't type into it", async ({ page, browser }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  const link = await copiedJoinLink(page);
  expect(link).toBe(appUrl(`sessions/${await sessionId(page)}?kind=desktop`));
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const viewer = await context.newPage();
  try {
    await viewer.goto(`${link}&egress=rects`);
    await desktopDrawn(viewer);
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    await pixelsEqualXwd(viewer, v);
    // The pointer is over the xterm already (the controller's), so keys would reach it.
    await clickXterm(page);
    await clickXterm(viewer);
    await viewer.keyboard.type('echo from-viewer > viewer.txt');
    await viewer.keyboard.press('Enter');
    await viewer.waitForTimeout(1500);
    expect(existsSync(path.join(v.dir, 'viewer.txt'))).toBe(false);
  } finally {
    await context.close();
  }
});

test("a closed desktop session's recording is listed with a Play link", async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  await openDesktop(page, desktop.target, 'rects');
  const id = await closeRecorded(page, state);
  // Recordings, found by the target: the row says Desktop and the target, and links to it.
  await page.getByTestId('app-nav-recordings').click();
  await page.getByTestId('app-recordings-more').click();
  await page.getByTestId('app-recordings-target').fill(desktop.target);
  await page.getByTestId('app-recordings-find').click();
  const link = page.getByTestId(`salsa-recording-${id}`);
  const row = page.locator('tr', { has: link });
  await expect(row).toContainText('Desktop', { timeout: 10_000 });
  await expect(row).toContainText(desktop.target);
  await expect(link).toHaveAttribute('href', `/app/recordings/${id}`);
  // It plays in the desktop player.
  await link.click();
  await expect(page.getByTestId('app-player-element')).toHaveJSProperty('kind', 'desktop');
});

test("input pauses while a desktop session's recording is behind", async ({ page }) => {
  // The second --dev server records fail_closed, with freeze_after_s = 5.
  const url = env('SALSA_AUTH_URL');
  desktop = await desktopFor(env('SALSA_E2E_AUTH_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects', '', url);
  const id = await sessionId(page);
  await clickXterm(page);
  const stall = async (stalled: boolean) => {
    const response = await page.request.post(`${url}/api/dev/sessions/${id}/spool`, { data: { stall: stalled } });
    expect(response.status()).toBe(200);
  };
  const paused = page.getByTestId('app-session-recording');
  await expect(paused).toBeHidden();
  // The spool stalls, and the screen changes without the page's input: the recording falls
  // behind, and input pauses.
  await stall(true);
  x11(v, 'xdotool', ['type', 'echo stalled']);
  x11(v, 'xdotool', ['key', 'Return']);
  await expect(paused).toBeVisible({ timeout: 8000 });
  // Typed now, it never runs, not even after the resume.
  await page.keyboard.type('echo never > never.txt');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(500);
  await stall(false);
  await expect(paused).toBeHidden({ timeout: 3000 });
  await clickXterm(page);
  await page.keyboard.type('echo after > after.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'after.txt', 'after');
  expect(existsSync(path.join(v.dir, 'never.txt'))).toBe(false);
});
