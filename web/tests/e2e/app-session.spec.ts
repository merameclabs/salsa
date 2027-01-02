// The session view on the `--dev` server, through @salsa/elements:
// a terminal that opens, takes keys, goes full screen and closes (and stays open in its
// tab when the person goes Back); a vnc desktop that takes the
// pointer and keys; and the escape chord, which leaves the session for its toolbar.

import { existsSync } from 'node:fs';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import {
  PROMPT,
  appUrl,
  audited,
  desktopPoint,
  elementStatus,
  focused,
  gatewayShows,
  hookOf,
  sessionOpen,
  withTheme,
} from './app-helpers.ts';
import { type Desktop, desktopFor, env, pointerAt, x11 } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a terminal opens in the app through the elements, and closes @app', async ({ page }) => {
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await expect(page).toHaveURL(appUrl('targets/dev-ssh'));
  await expect(page.getByTestId('app-session-target')).toHaveText('dev-ssh');
  // The element, its status in words, and the focus in it once it is ready.
  const element = page.getByTestId('app-session-terminal');
  await expect(element).toBeVisible();
  expect(await element.evaluate((e) => e.localName)).toBe('salsa-terminal');
  const status = page.getByTestId('app-session-status');
  await expect(status).toHaveAttribute('role', 'status');
  await sessionOpen(page);
  await expect(page.getByTestId('app-session-error')).toBeHidden();
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  const opened = await elementStatus(page);
  expect(opened.role).toBe('controller');
  expect(opened.session).not.toBeNull();
  await gatewayShows(page, PROMPT);
  // Keys reach the shell.
  await page.keyboard.type(`printf 'app-%s\\n' $((6*7))`);
  await page.keyboard.press('Enter');
  await gatewayShows(page, '\napp-42');
  // The element fills the rest of the window: below the toolbar, to the bottom, and from the
  // navigation beside it (collapsed to its icons in a session) to the window's far side.
  const fill = await page.evaluate(() => {
    const r = document.querySelector('[data-testid="app-session-terminal"]')!.getBoundingClientRect();
    const side = document.querySelector('header.shell-banner')!.getBoundingClientRect();
    return { bottom: Math.round(r.bottom), height: innerHeight, width: Math.round(r.width), inner: innerWidth, side: Math.round(side.right) };
  });
  expect(fill.bottom).toBeGreaterThanOrEqual(fill.height - 32);
  expect(fill.side).toBeLessThanOrEqual(64);
  expect(fill.width).toBeGreaterThanOrEqual(fill.inner - fill.side - 64);
  // The toolbar, labelled, with the hint.
  const toolbar = page.getByTestId('app-session-toolbar');
  await expect(toolbar).toHaveAttribute('role', 'toolbar');
  await expect(toolbar).toHaveAccessibleName('Session');
  await expect(page.getByTestId('app-session-hint')).toHaveText('Ctrl+Alt+Shift+Enter leaves the session');
  // Full screen: the element itself.
  await page.getByTestId('app-session-fullscreen').click();
  await expect
    .poll(() => page.evaluate(() => (document.fullscreenElement as HTMLElement | null)?.dataset['testid'] ?? null))
    .toBe('app-session-terminal');
  await page.evaluate(() => document.exitFullscreen());
  await expect.poll(() => page.evaluate(() => document.fullscreenElement)).toBeNull();
  // Close: home, with the focus in the search; the server closed the session.
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
  const state = env('SALSA_E2E_STATE');
  await expect.poll(() => audited(state, 'session.closed', opened.session!), { timeout: 10_000 }).toBe(true);
  // Leaving by Back keeps the session in its tab, hidden; the banner shows Sessions (1),
  // and Forward shows it still open. Close then closes it.
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  const again = (await elementStatus(page)).session!;
  expect(again).not.toBe(opened.session);
  await page.goBack();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.getByTestId('app-nav-sessions')).toHaveText('Sessions (1)');
  await expect(page.getByTestId('app-session-terminal')).toBeHidden();
  await page.goForward();
  await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  await sessionOpen(page);
  expect((await elementStatus(page)).session).toBe(again);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(page.getByTestId('app-session-terminal')).toHaveCount(0);
  await expect.poll(() => audited(state, 'session.closed', again), { timeout: 10_000 }).toBe(true);
});

// The Product sign-off: the terminal's text has room
// from the app's frame on every side (`--salsa-terminal-padding`, the spacing scale's 12 px), in
// both themes, and its grid fits the space inside that room: at 1280 and after a resize to 768, no
// row or column cut off and no scrollbar.
for (const theme of ['light', 'dark'] as const) {
  test(`a terminal's text has room from the app's frame on every side, ${theme} @app`, async ({ page }) => {
    await withTheme(page, theme);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(appUrl('targets/dev-ssh'));
    await sessionOpen(page);
    await gatewayShows(page, PROMPT);
    const room = () =>
      page.getByTestId('app-session-terminal').evaluate((el) => {
        const box = el.shadowRoot!.querySelector<HTMLElement>('.terminal')!;
        const e = el.getBoundingClientRect();
        const c = box.querySelector('canvas')!.getBoundingClientRect();
        return {
          sides: [c.left - e.left, c.top - e.top, e.right - c.right, e.bottom - c.bottom].map((v) => Math.round(v)),
          scrolls: box.scrollWidth > box.clientWidth || box.scrollHeight > box.clientHeight,
          // The room is the terminal's, in its own background: not the app's surface.
          background: getComputedStyle(box).backgroundColor,
        };
      });
    for (const width of [1280, 768]) {
      await page.setViewportSize({ width, height: 800 });
      // The grid refits after a resize (debounced): every side has its room, and nothing scrolls.
      await expect
        .poll(async () => {
          const r = await room();
          return r.sides.every((side) => side >= 12) && !r.scrolls;
        })
        .toBe(true);
      const r = await room();
      // Exactly the room at the top and the left, where the grid starts.
      expect(r.sides.slice(0, 2), `${width} px`).toEqual([12, 12]);
      expect(r.background, `${width} px`).not.toBe('rgba(0, 0, 0, 0)');
      // The grid is no wider or taller than the space inside the room.
      const { cols, rows } = await hookOf(page).terminalSize();
      const fits = await page.getByTestId('app-session-terminal').evaluate((el, [c, n]) => {
        const box = el.shadowRoot!.querySelector<HTMLElement>('.terminal')!;
        const canvas = box.querySelector('canvas')!.getBoundingClientRect();
        return { cell: canvas.width / c!, line: canvas.height / n!, inner: [box.clientWidth - 24, box.clientHeight - 24] };
      }, [cols, rows]);
      expect(cols * fits.cell, `${width} px`).toBeLessThanOrEqual(fits.inner[0]!);
      expect(rows * fits.line, `${width} px`).toBeLessThanOrEqual(fits.inner[1]!);
    }
  });
}

// A window that holds the testenv's 1024x768 desktop at one CSS px a pixel, under the toolbar.
test.describe(() => {
  test.use({ viewport: { width: 1280, height: 1000 } });

  test('a vnc desktop opens in the app, and takes the pointer and keys @app', async ({ page }) => {
    desktop = await desktopFor(env('SALSA_E2E_STATE'));
    const v = desktop.vnc;
    await page.goto(appUrl(`?q=${desktop.target}`));
    await page.getByTestId(`salsa-target-${desktop.target}`).click();
    await expect(page.getByTestId('app-session-target')).toHaveText(desktop.target);
    const element = page.getByTestId('app-session-desktop');
    await expect(element).toHaveAttribute('protocol', 'vnc');
    await sessionOpen(page);
    await expect.poll(() => focused(page)).toBe('app-session-desktop');
    expect((await elementStatus(page, 'app-session-desktop')).role).toBe('controller');
    // A click at a point of the element's screen moves the X pointer there.
    const at = await desktopPoint(page, 300, 200);
    await page.mouse.click(at.x, at.y);
    await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: 300, y: 200 });
    // Typed text reaches the testenv's xterm, under the pointer: its shell makes the file.
    const marker = `appdesk${Date.now()}`;
    await page.keyboard.type(`touch ${marker}`);
    await page.keyboard.press('Enter');
    await expect.poll(() => existsSync(path.join(v.dir, marker)), { timeout: 5000 }).toBe(true);
    // The X pointer, from the page again.
    const later = await desktopPoint(page, 120, 90);
    await page.mouse.move(later.x, later.y);
    await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: 120, y: 90 });
    expect(x11(v, 'xdotool', ['getmouselocation']).toString()).toContain('x:120 y:90');
    await page.getByTestId('app-session-menu').click();
    await page.getByTestId('app-session-close').click();
    await expect(page.getByTestId('app-home')).toBeVisible();
  });
});

test('the escape chord leaves the session for its toolbar @app', async ({ page }) => {
  await page.goto(appUrl('targets/dev-ssh'));
  await sessionOpen(page);
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await gatewayShows(page, PROMPT);
  // Tab and Escape belong to the shell while it has the keyboard.
  await page.keyboard.press('Tab');
  await page.keyboard.press('Escape');
  expect(await focused(page)).toBe('app-session-terminal');
  await gatewayShows(page, '^[');
  // Ctrl+C clears the line they made.
  await page.keyboard.press('Control+C');
  // The chord: the focus on Full screen, and the chord itself not sent. The listener is in place
  // before the chord is pressed: an evaluate and a key press reach the page by separate paths.
  await page.evaluate(() => {
    (window as unknown as { escapes: Promise<boolean> }).escapes = new Promise<boolean>((resolve) => {
      document.addEventListener('salsa-escape', (e) => resolve(e.cancelable), { once: true });
    });
  });
  await page.keyboard.press('Control+Alt+Shift+Enter');
  expect(await page.evaluate(() => (window as unknown as { escapes: Promise<boolean> }).escapes)).toBe(true);
  await expect(page.getByTestId('app-session-fullscreen')).toBeFocused();
  const ring = await page.getByTestId('app-session-fullscreen').evaluate((e) => getComputedStyle(e).outlineStyle);
  expect(ring).toBe('solid');
  // Tab and Shift+Tab move along the actions (Agent, Files, Full screen, the Session menu); Enter on Full
  // screen works.
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('app-session-menu')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(page.getByTestId('app-session-fullscreen')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(page.getByTestId('app-session-files')).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(page.getByTestId('app-session-agent')).toBeFocused();
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('app-session-fullscreen')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect
    .poll(() => page.evaluate(() => (document.fullscreenElement as HTMLElement | null)?.dataset['testid'] ?? null))
    .toBe('app-session-terminal');
  await page.evaluate(() => document.exitFullscreen());
  await expect.poll(() => page.evaluate(() => document.fullscreenElement)).toBeNull();
  // Back into the terminal: the shell takes keys again, and the chord didn't reach it.
  await page.getByTestId('app-session-terminal').click();
  await page.keyboard.type(`printf 'esc-%s\\n' $((5*5))`);
  await page.keyboard.press('Enter');
  await gatewayShows(page, '\nesc-25');
  await page.keyboard.press('Control+Alt+Shift+Enter');
  await expect(page.getByTestId('app-session-fullscreen')).toBeFocused();
  // Tab to the Session menu, ArrowUp to Close (its last item) and Enter: home, the focus in the
  // search.
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('app-session-menu')).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(page.getByTestId('app-session-close')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('salsa-targets-search')).toBeFocused();
});

// What a person coming from Guacamole's clipboard box expects:
// Ctrl+Shift+V pastes the local clipboard into a terminal, with no menu in between; and a
// selection in the terminal reaches the local clipboard.
test('a terminal pastes the local clipboard with Ctrl+Shift+V, and a selection reaches it @app', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: salsaUrl() });
  await page.goto(appUrl('targets/dev-ssh'));
  await sessionOpen(page);
  await expect.poll(() => focused(page)).toBe('app-session-terminal');
  await gatewayShows(page, PROMPT);
  await page.evaluate(() => navigator.clipboard.writeText("printf 'pasted-%s\\n' $((6*7))"));
  await page.keyboard.press('Control+Shift+V');
  await gatewayShows(page, "printf 'pasted-%s\\n' $((6*7))");
  await page.keyboard.press('Enter');
  await gatewayShows(page, '\npasted-42');
  // A drag across the whole terminal selects its screen, which ghostty-web copies on release. It
  // starts and ends in the room around the text, which takes a press as one at the nearest cell.
  await page.evaluate(() => navigator.clipboard.writeText(''));
  const box = (await page.getByTestId('app-session-terminal').boundingBox())!;
  await page.mouse.move(box.x + 4, box.y + 4);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width - 4, box.y + box.height - 4, { steps: 5 });
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toMatch(/^pasted-42$/m);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
});
