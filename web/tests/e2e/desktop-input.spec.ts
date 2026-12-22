
import { type Locator, type Page, expect, test } from '@playwright/test';

import { PROMPT, copiedJoinLink, focused, hookOf, openAppShell, screenText, sessionOpen } from './app-helpers.ts';
import {
  accessibleDescriptions,
  choose,
  clickXterm,
  closeSession,
  desktopDrawn,
  desktopElement,
  desktopInput,
  desktopKeyboard,
  desktopKeys,
  desktopPoint,
  openDesktop,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, keyEvents, rdpDesktopFor, startXev, typeKeys } from './desktop-helpers.ts';

// A desktop's keyboard in the app: composed text through the hidden
// text field, an RDP desktop's translated mode, the Session menu's keys (the old page's toolbar),
// the escape chord, which lands on the session's Full screen with Close next, and the question on
// leaving. Each test has its own testenv and target, as the other desktop specs do.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

const HINT = 'Ctrl+Alt+Shift+Enter leaves the session';
/** The text field's accessible name. */
const INPUT = 'Desktop keyboard input';
/** The tab stops the escape chord leaves the keyboard at: the session's toolbar's first two. */
const FULL_SCREEN = 'app-session-fullscreen';
const MENU = 'app-session-menu';
const RETURN = 0xff0d;

test('composed text reaches a vnc desktop: accents, CJK and emoji', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  // The desktop's keyboard is its text field: a click on the canvas gives it focus.
  await expect(desktopInput(page)).toBeFocused();
  await page.keyboard.type('echo ');
  // Text with no key event, as an emoji picker or a dead key gives it.
  await page.keyboard.insertText('é日本😀');
  await page.keyboard.type('-');
  // An IME: a composition that changes as it goes, and ends with its text.
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Input.imeSetComposition', { text: 'に', selectionStart: 1, selectionEnd: 1 });
  await cdp.send('Input.imeSetComposition', { text: 'にほん', selectionStart: 3, selectionEnd: 3 });
  await cdp.send('Input.insertText', { text: '日本語' });
  await page.keyboard.type(' > composed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'composed.txt', 'é日本😀-日本語');
  // Each code point went once, as a keysym pressed and released: no key of the composition.
  const presses = (await desktopKeys(page)).filter((k) => k.down).map((k) => k.keysym);
  for (const [keysym, count] of [
    [0xe9, 1],
    [0x0101f600, 1],
    [0x010065e5, 2],
    [0x0100672c, 2],
    [0x01008a9e, 1],
    [0x0100306b, 0],
  ] as const) {
    expect(presses.filter((k) => k === keysym)).toHaveLength(count);
  }
  // The field keeps nothing of what was typed.
  await expect(desktopInput(page)).toHaveValue('');
});

test('an rdp desktop takes typing in translated mode by default', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  // Mixed case and shifted punctuation, with Shift held as a person holds it: the adapter finds
  // each character's key in the server's layout.
  await typeKeys(page, 'echo Typed-In_Salsa:42 +ok > t.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 't.txt', 'Typed-In_Salsa:42 +ok');
  const keys = await desktopKeys(page);
  expect(keys.length).toBeGreaterThan(40);
  for (const k of keys) {
    expect(k.scancode).toBeNull();
    expect(typeof k.keysym).toBe('number');
  }
  expect(keys.filter((k) => k.down).at(-1)?.keysym).toBe(RETURN);
});

/** The terminal the session view shows. */
function terminal(page: Page): Locator {
  return page.locator('[data-testid="app-session-terminal"]:not([hidden])');
}

test('the toolbar sends Ctrl+Alt+Del, Win and Alt+Tab to the X server', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  // The keys are the Session menu's, in the session's toolbar.
  await expect(page.getByTestId('app-session-toolbar')).toBeVisible();
  await page.getByTestId('app-session-menu').click();
  await expect(page.getByTestId('app-session-menu-ctrl-alt-del')).toHaveText('Send Ctrl+Alt+Del');
  await expect(page.getByTestId('app-session-menu-win')).toHaveText('Send the Windows key');
  await expect(page.getByTestId('app-session-menu-alt-tab')).toHaveText('Send Alt+Tab');
  await page.keyboard.press('Escape');
  // In a window at the screen's lower right, printing key events.
  const xev = startXev(v, ['-geometry', '300x200+650+450', '-event', 'keyboard']);
  try {
    // The X server gives keys to the window under its pointer: xev's, once the pointer is there.
    // xev has no ready signal: a key is pressed until its first line appears.
    const over = await desktopPoint(page, 800, 550);
    await page.mouse.click(over.x, over.y);
    await expect
      .poll(
        async () => {
          await page.keyboard.press('z');
          return keyEvents(xev.out()).includes('release z');
        },
        { timeout: 5000 },
      )
      .toBe(true);
    // A key the user holds is released before a button's keys go.
    await page.keyboard.down('q');
    await expect.poll(() => keyEvents(xev.out()).at(-1), { timeout: 3000 }).toBe('press q');
    let seen = keyEvents(xev.out()).length;
    const sends = async (item: string, events: string[]) => {
      await choose(page, item);
      await expect.poll(() => keyEvents(xev.out()).slice(seen), { timeout: 3000 }).toEqual(events);
      seen += events.length;
      // Focus returns to the desktop's text field.
      await expect(desktopInput(page)).toBeFocused();
    };
    await sends('ctrl-alt-del', [
      'release q',
      'press Control_L',
      'press Alt_L',
      'press Delete',
      'release Delete',
      'release Alt_L',
      'release Control_L',
    ]);
    await page.keyboard.up('q');
    await sends('win', ['press Super_L', 'release Super_L']);
    await sends('alt-tab', ['press Alt_L', 'press Tab', 'release Tab', 'release Alt_L']);
  } finally {
    xev.child.kill();
  }
});

test('the escape chord moves focus out of the desktop, and the hint names it', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  // The hint, which the text field's description names (the browser's accessibility tree: the
  // field is in the element's shadow root, the hint in the page).
  await expect(page.getByTestId('app-session-hint')).toHaveText(HINT);
  await expect(desktopInput(page)).toHaveAttribute('aria-label', INPUT);
  await expect.poll(() => accessibleDescriptions(page, INPUT)).toEqual([HINT]);
  // The text field is the desktop's one tab stop.
  await expect(desktopElement(page).getByTestId('desktop-canvas')).toHaveAttribute('tabindex', '-1');

  await clickXterm(page);
  await expect(desktopInput(page)).toBeFocused();
  await page.evaluate(() => {
    const w = window as unknown as { chordKeydowns: boolean[] };
    w.chordKeydowns = [];
    // In the bubble phase, after the page's own handlers: what they left of each Enter keydown.
    document.addEventListener('keydown', (e) => {
      if (e.code === 'Enter') w.chordKeydowns.push(e.defaultPrevented);
    });
  });
  // A key held as the chord comes, and the chord's own modifiers.
  await page.keyboard.down('a');
  await page.keyboard.down('Control');
  await page.keyboard.down('Alt');
  await page.keyboard.down('Shift');
  await page.keyboard.down('Enter');
  expect(await focused(page)).toBe(FULL_SCREEN);
  let keys = await desktopKeys(page);
  // No Return was sent, and everything held was released: `a` and the three modifiers.
  expect(keys.some((k) => k.keysym === RETURN)).toBe(false);
  const held = new Set<number>();
  for (const k of keys) {
    if (k.down) held.add(k.keysym!);
    else held.delete(k.keysym!);
  }
  expect([...held]).toEqual([]);
  expect(keys.filter((k) => !k.down).map((k) => k.keysym)).toEqual(expect.arrayContaining([0x61, 0xffe3, 0xffe9, 0xffe1]));
  // The chord held: its repeats, with focus on the button now, are prevented too, so the button
  // isn't pressed by the Enter that moved focus to it.
  const sentBefore = keys.length;
  await page.keyboard.down('Enter');
  await page.keyboard.down('Enter');
  expect(await page.evaluate(() => (window as unknown as { chordKeydowns: boolean[] }).chordKeydowns)).toEqual([true, true, true]);
  for (const key of ['Enter', 'Shift', 'Alt', 'Control', 'a']) await page.keyboard.up(key);
  keys = await desktopKeys(page);
  expect(keys.length).toBe(sentBefore);
  expect(await focused(page)).toBe(FULL_SCREEN);
  // The Enter didn't press Full screen.
  expect((await desktopKeyboard(page)).fullscreen).toBe(false);
  // From there Tab leaves, as on any page: to the Session menu, the next of the bar's actions.
  await page.keyboard.press('Tab');
  expect(await focused(page)).toBe(MENU);
  await page.keyboard.press('Shift+Tab');
  expect(await focused(page)).toBe(FULL_SCREEN);
  expect((await desktopKeys(page)).length).toBe(sentBefore);
});

test("a viewer's escape chord moves focus out of the desktop, which has no toolbar", async ({ page, browser }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  const link = await copiedJoinLink(page);
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const viewer = await context.newPage();
  try {
    await viewer.goto(link);
    // Drawn, not only open: until the desktop's first surface its keys aren't the desktop's, and a
    // Tab leaves the text field as on any page (the old page's test, which waited for `open`,
    // failed so once).
    await desktopDrawn(viewer);
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    // A viewer has none of the desktop's keys: its Session menu's items are the join link and Close.
    await viewer.getByTestId('app-session-menu').click();
    const items = await viewer
      .getByTestId('app-session-menu-list')
      .getByRole('menuitem')
      .evaluateAll((list) => list.map((b) => (b as HTMLElement).dataset['testid']));
    expect(items).toEqual(['app-session-menu-copy-link', 'app-session-close']);
    await expect(viewer.getByTestId('app-session-menu-copy-link')).toBeVisible();
    await viewer.keyboard.press('Escape');
    await clickXterm(viewer);
    await expect(desktopInput(viewer)).toBeFocused();
    // Tab is the desktop's here, as every key is: the chord is the way out.
    await viewer.keyboard.press('Tab');
    await expect(desktopInput(viewer)).toBeFocused();
    await viewer.keyboard.press('Control+Alt+Shift+Enter');
    expect(await focused(viewer)).toBe(FULL_SCREEN);
    // The Enter didn't press the button it moved focus to: the session is still open, and not
    // full screen.
    await viewer.waitForTimeout(300);
    await sessionOpen(viewer);
    await sessionOpen(page);
    expect((await desktopKeyboard(viewer)).fullscreen).toBe(false);
  } finally {
    await context.close();
  }
});

test('the escape chord moves focus out of a terminal', async ({ page }) => {
  await openAppShell(page);
  await terminal(page).click();
  const before = await screenText(page);
  await page.keyboard.down('Control');
  await page.keyboard.down('Alt');
  await page.keyboard.down('Shift');
  await page.keyboard.press('Enter');
  expect(await focused(page)).toBe(FULL_SCREEN);
  for (const key of ['Shift', 'Alt', 'Control']) await page.keyboard.up(key);
  // The Enter wasn't the shell's: no new prompt came.
  await page.waitForTimeout(300);
  expect(await screenText(page)).toBe(before);
  expect((await screenText(page)).split(PROMPT).length).toBe(before.split(PROMPT).length);
  // Tab leaves from there; the terminal still takes keys when it has focus again.
  await terminal(page).click();
  await page.keyboard.type('echo back-in');
  await page.keyboard.press('Enter');
  await expect.poll(() => screenText(page)).toContain('\nback-in');
});

test('a drag holds its button from the press to the release', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  // On the root window, outside the xterm, as xev sees it.
  const xev = startXev(v, ['-root', '-event', 'button']);
  /** Each button event at the root: `press 700,600`, `release 900,700`. */
  const buttons = () =>
    xev
      .out()
      .split('\n\n')
      .map((block) => {
        const kind = /^(ButtonPress|ButtonRelease) event/m.exec(block);
        const at = /root:\((\d+),(\d+)\)/.exec(block);
        return kind === null || at === null ? null : `${kind[1] === 'ButtonPress' ? 'press' : 'release'} ${at[1]},${at[2]}`;
      })
      .filter((e) => e !== null);
  try {
    // xev has no ready signal: click until its first line appears.
    const warm = await desktopPoint(page, 850, 650);
    await expect
      .poll(
        async () => {
          await page.mouse.click(warm.x, warm.y);
          return xev.out().includes('ButtonRelease');
        },
        { timeout: 5000 },
      )
      .toBe(true);
    await page.waitForTimeout(300);
    const before = buttons().length;
    // The press gives the desktop's text field the focus, by way of the canvas: that must not
    // let go of the button.
    const [from, to] = [await desktopPoint(page, 700, 600), await desktopPoint(page, 900, 700)];
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(to.x, to.y, { steps: 5 });
    await page.waitForTimeout(200);
    expect(buttons().slice(before)).toEqual(['press 700,600']);
    await page.mouse.up();
    await expect.poll(() => buttons().slice(before), { timeout: 3000 }).toEqual(['press 700,600', 'release 900,700']);
    await expect(desktopInput(page)).toBeFocused();
  } finally {
    xev.child.kill();
  }
});

test('leaving the page with a desktop open asks first', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  const dialogs: string[] = [];
  // Playwright accepts a dialog by itself only while nothing listens: this one answers it.
  page.on('dialog', (dialog) => {
    dialogs.push(dialog.type());
    void dialog.accept();
  });
  // Chromium asks only on a page the user has touched.
  await clickXterm(page);
  await page.reload();
  expect(dialogs).toEqual(['beforeunload']);

  // Open again (the reloaded deep link opens it), touch the page, and Close the session: now the
  // page leaves without a question.
  await desktopDrawn(page);
  await clickXterm(page);
  await closeSession(page);
  await page.reload();
  expect(dialogs).toEqual(['beforeunload']);
  // A terminal session never asks.
  await openAppShell(page);
  await terminal(page).click();
  await page.reload();
  expect(dialogs).toEqual(['beforeunload']);
});
