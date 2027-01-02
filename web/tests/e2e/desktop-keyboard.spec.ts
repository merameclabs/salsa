import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

import { type CDPSession, type Page, expect, test } from '@playwright/test';

import { LAYOUTS, LAYOUT_CODES, SKIP } from '../../packages/client/src/layouts.ts';
import { appUrl, focused, openFromHome, panel, panelOpen } from './app-helpers.ts';
import {
  choose,
  clickXterm,
  closeSession,
  desktopClipboard,
  desktopDrawn,
  desktopInput,
  desktopKeyboard,
  desktopKeys,
  desktopStats,
  detail,
  devStats,
  grantClipboard,
  openDesktop,
  savePreferences,
  toasts,
  withPreferences,
} from './desktop-app-helpers.ts';
import { type Desktop, type Rdp, desktopFor, env, fileHolds, rdpDesktopFor, setLocalClipboard, typeKeys, x11, xGet } from './desktop-helpers.ts';

// The keyboard in the app: the layout an rdp desktop connects with and its mode, the
// lock states, AltGr on Windows, Cmd as Ctrl, full screen with keyboard lock, and the Session
// menu's Paste (the old page's Paste button). The first three run on rdp testenvs, the rest on
// vnc ones, each its own.
//
// - The keyboard setting and Cmd as Ctrl are the person's Preferences. The `--dev` server's one
//   user is every parallel test's, so a test's page answers them itself, and keeps what its
//   Preferences save (desktop-app-helpers.ts's `withPreferences`).
// - The details' Keyboard (the old page's status bar's `keyboard: …`) is read once nothing more
//   is typed: opening the details shrinks the desktop's box, which an rdp desktop follows.
//
// - Headless Chromium's `getLayoutMap()` is empty: a test that needs a layout stubs it
//   before the page loads, with an init script; one that needs a platform stubs
//   `navigator.platform` the same way.
// - FreeRDP's shadow server ignores Unicode and synchronize events, and logs a line for each one,
//   asynchronously: the tests count those lines, with a deadline.
// - Playwright's keys always reach the page: what keyboard lock takes from the browser is
//   for a check by hand to show.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

const ESCAPE = 0xff1b;
const CONTROL_L = 0xffe3;
const SUPER_L = 0xffeb;
const SHIFT_L = 0xffe1;
const INSERT = 0xff63;
const SYNC_LINE = 'x11_shadow_input_synchronize_event';

/** `getLayoutMap()` resolves to `id`'s base layer, with `Dead` for its skipped keys. */
async function stubLayout(page: Page, id: string): Promise<void> {
  const layout = LAYOUTS.find((l) => l.id === id)!;
  const chars = [...layout.base];
  const entries = LAYOUT_CODES.map((code, i) => [code, chars[i] === SKIP ? 'Dead' : chars[i]!] as [string, string]);
  await page.addInitScript((map: [string, string][]) => {
    const keyboard = (navigator as unknown as { keyboard: { getLayoutMap: () => Promise<Map<string, string>> } }).keyboard;
    keyboard.getLayoutMap = async () => new Map(map);
  }, entries);
}

/** `navigator.platform` reads `platform`. */
async function stubPlatform(page: Page, platform: string): Promise<void> {
  await page.addInitScript((p: string) => {
    Object.defineProperty(Navigator.prototype, 'platform', { get: () => p });
  }, platform);
}

/** The test hook's keyboard. */
function keyboard(page: Page) {
  return desktopKeyboard(page);
}

/** The Preferences' keyboard layout's chosen option's text. */
function chosen(page: Page): Promise<string | null> {
  return page.getByTestId('app-prefs-layout').locator('option:checked').textContent();
}

/** How many lines of the rdp testenv's shadow server log hold `pattern`. */
function shadowCount(rdp: Rdp, pattern: string): number {
  if (!existsSync(rdp.log_file)) return 0;
  return readFileSync(rdp.log_file, 'utf8').split('\n').filter((l) => l.includes(pattern)).length;
}

/** Clicks the session bar's empty room: the desktop loses the keyboard. */
async function blurDesktop(page: Page): Promise<void> {
  // A click in the bar after its one tab, outside the desktop (the heading is a screen reader's).
  const tabs = page.getByTestId('app-tabs');
  const bar = (await tabs.boundingBox())!;
  await tabs.click({ position: { x: bar.width - 8, y: bar.height / 2 } });
  await expect(desktopInput(page)).not.toBeFocused();
}

/** Opens `target` from home, as a person opens it again, and waits until its desktop is drawn. */
async function openAgain(page: Page, target: string): Promise<void> {
  await openFromHome(page, target);
  await desktopDrawn(page);
}

test('a detected layout opens an rdp desktop in physical mode with that layout', async ({ page }) => {
  await stubLayout(page, 'de');
  await withPreferences(page, { keyboard_layout: 'auto' });
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktop = d;
  await page.goto(appUrl('preferences'));
  await expect.poll(() => chosen(page)).toBe('Automatic (detect the layout)');
  await openDesktop(page, d.target);
  const k = await keyboard(page);
  expect(k).toMatchObject({ mode: 'scancode', layout: 'de', detected: 'de', setting: 'auto' });
  await expect.poll(async () => (await devStats(page))['keyboard']).toEqual({
    layout: 'de',
    klid: 1031,
    type: 4,
    subtype: 0,
  });
  // Typed keys go as scancodes; the shadow server's X layout (US) makes their characters.
  await clickXterm(page);
  await typeKeys(page, 'echo physical-de > de.txt');
  await page.keyboard.press('Enter');
  await fileHolds(d.vnc, 'de.txt', 'physical-de');
  const presses = (await desktopKeys(page)).filter((key) => key.down);
  expect(presses.length).toBeGreaterThan(20);
  for (const key of presses) expect(key.scancode).not.toBeNull();
  // Composed text goes as a keysym, and a German session sends it as a Unicode event.
  await page.keyboard.insertText('é');
  expect((await desktopKeys(page)).filter((key) => key.down).at(-1)?.keysym).toBe(0xe9);
  await expect.poll(async () => (await devStats(page))['keys']['unicode']).toBe(1);
  await expect(await detail(page, 'keyboard')).toHaveText('Physical, German');
});

test('with no layout detected an rdp desktop stays translated, and the setting overrides detection', async ({ page }) => {
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktop = d;
  await withPreferences(page, { keyboard_layout: 'auto' });
  // Headless: nothing detected, so Automatic is translated mode, with no layout.
  await page.goto(appUrl('preferences'));
  await expect.poll(() => chosen(page)).toBe('Automatic (detect the layout)');
  await openDesktop(page, d.target);
  expect(await keyboard(page)).toMatchObject({ mode: 'keysym', layout: null, detected: null });
  expect((await devStats(page))['keyboard']).toEqual({ layout: null, klid: 1033, type: 4, subtype: 0 });
  await expect(await detail(page, 'keyboard')).toHaveText('Translated');
  await closeSession(page);
  // French, chosen: physical at the next open.
  await savePreferences(page, { layout: 'fr' });
  await openAgain(page, d.target);
  expect(await keyboard(page)).toMatchObject({ mode: 'scancode', layout: 'fr', setting: 'fr' });
  await expect.poll(async () => (await devStats(page))['keyboard']['layout']).toBe('fr');
  await expect(await detail(page, 'keyboard')).toHaveText('Physical, French');
  await closeSession(page);
  // A German keyboard, with the setting translated: translated. The setting survives the reload.
  await savePreferences(page, { layout: 'translated' });
  await stubLayout(page, 'de');
  await page.reload();
  await expect.poll(() => chosen(page)).toBe('Translated (any layout)');
  await openAgain(page, d.target);
  expect(await keyboard(page)).toMatchObject({ mode: 'keysym', layout: null, detected: 'de', setting: 'translated' });
  expect((await devStats(page))['keyboard']['layout']).toBeNull();
  await expect(await detail(page, 'keyboard')).toHaveText('Translated');
});

// Playwright's `type` (the harness's `browser type` too) and an on-screen keyboard send a
// character that needs Shift with no Shift down: `$` is a keydown of `Digit4` whose key is `$`.
// It goes as its keysym with Left Shift around it (unshifted.ts): the shadow server types it by
// Shift and its key in either mode, where its scancode alone typed `4` and its Unicode event
// nothing.
for (const [mode, layout, sent] of [
  ['translated', 'translated', 'keysym'],
  ['physical', 'us', 'scancode'],
] as const) {
  test(`characters typed with no Shift down reach an rdp desktop in ${mode} mode`, async ({ page }) => {
    const d = await rdpDesktopFor(env('SALSA_E2E_STATE'));
    desktop = d;
    await withPreferences(page, { keyboard_layout: layout });
    await openDesktop(page, d.target);
    expect((await keyboard(page)).mode).toBe(sent);
    await clickXterm(page);
    await page.keyboard.type('echo AGENT_$((6*7)) > typed.txt');
    await page.keyboard.press('Enter');
    await fileHolds(d.vnc, 'typed.txt', 'AGENT_42', 5000);
    // `$` went as Shift around its keysym, and no character went as a Unicode event.
    const keys = await desktopKeys(page);
    const dollar = keys.findIndex((k) => k.keysym === 0x24 && k.down);
    expect(keys.slice(dollar - 1, dollar + 3).map((k) => [k.keysym, k.scancode, k.down])).toEqual([
      [SHIFT_L, null, true],
      [0x24, null, true],
      [0x24, null, false],
      [SHIFT_L, null, false],
    ]);
    expect((await devStats(page))['keys']['unicode']).toBe(0);
  });
}

test('characters typed with no Shift down reach a vnc desktop that types by the keys', async ({ page }) => {
  // TigerVNC with -RawKeyboard types a key sent with its scancode by the scancode alone (QEMU's
  // Extended Key Event): `$` on Digit4 with no Shift typed `4` there.
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--server', 'tigervnc', '--raw-keyboard']);
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  await page.keyboard.type('echo AGENT_$((6*7)) > typed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desktop.vnc, 'typed.txt', 'AGENT_42', 5000);
  await expect.poll(async () => (await devStats(page))['keyboard']).toMatchObject({ qemu_keys: true });
});

test('the lock states reach an rdp desktop when it takes focus', async ({ page }) => {
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktop = d;
  const rdp = d.vnc;
  const before = shadowCount(rdp, SYNC_LINE);
  await openDesktop(page, d.target);
  // Opening sends none.
  expect((await keyboard(page)).syncs).toEqual([]);
  // A click into the desktop and a key: one Sync, with no lock on (headless).
  await clickXterm(page);
  await page.keyboard.press('a');
  expect((await keyboard(page)).syncs).toEqual([0]);
  await expect.poll(() => shadowCount(rdp, SYNC_LINE) - before, { timeout: 5000 }).toBe(1);
  await page.keyboard.press('b');
  expect((await keyboard(page)).syncs).toEqual([0]);
  // A blur, a new focus and a key: one more of each.
  await blurDesktop(page);
  await clickXterm(page);
  await page.keyboard.press('c');
  expect((await keyboard(page)).syncs).toEqual([0, 0]);
  await expect.poll(() => shadowCount(rdp, SYNC_LINE) - before, { timeout: 5000 }).toBe(2);
  await expect.poll(async () => (await devStats(page))['keys']['syncs']).toBe(2);
});

test('a second target clicked while the first opens changes nothing', async ({ page }) => {
  // A vnc target, then an rdp one before the first has answered: the app opens each in its own
  // tab, and the vnc desktop as a vnc desktop, keysyms with no layout, whatever the rdp click
  // chose for its own. Its lock states go as a vnc desktop's (the VNC keyboard extensions).
  const vnc = await desktopFor(env('SALSA_E2E_STATE'));
  const rdp = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  desktop = {
    ...vnc,
    done: async () => {
      await vnc.done();
      await rdp.done();
    },
  };
  await stubLayout(page, 'de');
  await withPreferences(page, { keyboard_layout: 'auto' });
  await page.goto(appUrl());
  const links = page.locator(`[data-testid="salsa-target-${vnc.target}"], [data-testid="salsa-target-${rdp.target}"]`);
  await expect(links).toHaveCount(2);
  // Both clicks in one task: the second comes before anything of the first has answered.
  await links.evaluateAll(
    (els, [first, second]) => {
      for (const name of [first, second]) (els.find((e) => e.getAttribute('data-testid') === `salsa-target-${name}`) as HTMLElement).click();
    },
    [vnc.target, rdp.target],
  );
  // The rdp desktop opened in its own tab, physical, as it chose.
  await panelOpen(panel(page, rdp.target), 30_000);
  await expect.poll(async () => (await desktopKeyboard(page, `app-panel-${rdp.target}`)).mode).toBe('scancode');
  // The vnc one, shown.
  await page.getByTestId(`app-tab-${vnc.target}`).click();
  await expect(page.getByTestId('app-session-target')).toHaveText(vnc.target);
  await panelOpen(panel(page, vnc.target));
  // The page sends keys only once the desktop has drawn its first frame, as openDesktop waits.
  await expect.poll(async () => (await desktopStats(page)).frames, { timeout: 10_000 }).toBeGreaterThan(0);
  await clickXterm(page);
  await page.keyboard.press('a');
  const k = await keyboard(page);
  expect(k.mode).toBe('keysym');
  expect(k.layout).toBeNull();
  expect(k.syncs).toEqual([0]);
  expect((await desktopKeys(page)).at(-1)?.keysym).toBe(0x61);
});

/** A key event through CDP, as a Windows browser reports it. */
async function cdpKey(
  cdp: CDPSession,
  type: 'rawKeyDown' | 'keyDown' | 'keyUp',
  key: string,
  code: string,
  vk: number,
  modifiers: number,
  text?: string,
): Promise<void> {
  await cdp.send('Input.dispatchKeyEvent', {
    type,
    key,
    code,
    windowsVirtualKeyCode: vk,
    modifiers,
    ...(text === undefined ? {} : { text, unmodifiedText: text }),
  });
}

test('a vnc desktop types by the keys where the server takes them, and keeps its lock keys', async ({ page }) => {
  // The VNC keyboard extensions. TigerVNC with -RawKeyboard types a key sent as QEMU's Extended
  // Key Event by its scancode, in its own (US) layout, as QEMU does; its Caps Lock is on before
  // the page opens it.
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--server', 'tigervnc', '--raw-keyboard']);
  x11(desktop.vnc, 'xdotool', ['key', 'Caps_Lock']);
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  await page.keyboard.type('touch kb-');
  // `a` on the key a US layout calls Q, as an AZERTY keyboard reports it: the server types q.
  const cdp = await page.context().newCDPSession(page);
  await cdpKey(cdp, 'keyDown', 'a', 'KeyQ', 0x41, 0, 'a');
  await cdpKey(cdp, 'keyUp', 'a', 'KeyQ', 0x41, 0);
  await page.keyboard.press('Enter');
  // Lower case: the page's lock states (none on, headless) turned the server's Caps Lock off first.
  await expect.poll(() => existsSync(`${desktop!.vnc.dir}/kb-q`), { timeout: 5000 }).toBe(true);
  expect(existsSync(`${desktop.vnc.dir}/kb-a`)).toBe(false);
  expect((await keyboard(page)).syncs).toEqual([0]);
  await expect
    .poll(async () => (await devStats(page))['keyboard'])
    .toMatchObject({ qemu_keys: true, lock_toggles: 1, leds: 0 });
  // A program on the desktop turns Caps Lock on: the session hears it, and the page's next key
  // turns it off again before it types.
  x11(desktop.vnc, 'xdotool', ['key', 'Caps_Lock']);
  await expect.poll(async () => (await devStats(page))['keyboard']['leds'], { timeout: 5000 }).toBe(4);
  await page.keyboard.type('touch kb-b');
  await page.keyboard.press('Enter');
  await expect.poll(() => existsSync(`${desktop!.vnc.dir}/kb-b`), { timeout: 5000 }).toBe(true);
  await expect
    .poll(async () => (await devStats(page))['keyboard'])
    .toMatchObject({ qemu_keys: true, lock_toggles: 2, leds: 0 });
});

test('Windows AltGr types its character on a vnc desktop, with no Control', async ({ page }) => {
  await stubPlatform(page, 'Win32');
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  await page.keyboard.type('echo a');
  const sentBefore = (await desktopKeys(page)).length;
  // AltGr+Q on a German keyboard, as Windows reports it: ControlLeft, then AltRight (AltGraph), back
  // to back (CDP stamps them as they arrive), then `@` on KeyQ with Control and Alt set.
  const cdp = await page.context().newCDPSession(page);
  const CTRL = 2;
  const ALT = 1;
  await cdpKey(cdp, 'rawKeyDown', 'Control', 'ControlLeft', 0x11, CTRL);
  await cdpKey(cdp, 'rawKeyDown', 'AltGraph', 'AltRight', 0x12, CTRL | ALT);
  await cdpKey(cdp, 'keyDown', '@', 'KeyQ', 0x51, CTRL | ALT, '@');
  await cdpKey(cdp, 'keyUp', '@', 'KeyQ', 0x51, CTRL | ALT);
  await cdpKey(cdp, 'keyUp', 'Control', 'ControlLeft', 0x11, ALT);
  await cdpKey(cdp, 'keyUp', 'AltGraph', 'AltRight', 0x12, 0);
  await page.keyboard.type('b > altgr.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desktop.vnc, 'altgr.txt', 'a@b');
  const sent = (await desktopKeys(page)).slice(sentBefore);
  expect(sent.some((key) => key.keysym === CONTROL_L)).toBe(false);
  const altgr = sent.slice(0, 4).map((key) => [key.keysym, key.down]);
  expect(altgr).toEqual([
    [0xfe03, true],
    [0x40, true],
    [0x40, false],
    [0xfe03, false],
  ]);
});

test('with Cmd as Ctrl, Meta+C interrupts a command on a vnc desktop', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await withPreferences(page, { cmd_as_ctrl: 'auto' });
  // Off by default on Linux: Automatic, which is off in the open desktop.
  await page.goto(appUrl('preferences'));
  await expect(page.getByTestId('app-prefs-cmd-ctrl-auto')).toBeChecked();
  await openDesktop(page, desktop.target);
  expect((await keyboard(page)).cmdCtrl).toBe(false);
  // On, saved in Preferences: the open desktop takes it at once.
  await savePreferences(page, { cmdCtrl: 'on' });
  await page.goBack();
  await desktopDrawn(page);
  expect((await keyboard(page)).cmdCtrl).toBe(true);
  await clickXterm(page);
  // The command is the terminal's foreground job before Meta+C: a ^C that reaches the pty while
  // bash is still starting it interrupts bash, not the command, which then sleeps on. The job's
  // own process writes the marker, after bash gave it the terminal; it then becomes the sleep.
  await page.keyboard.type("bash -c 'touch sleeping.txt; exec sleep 30'");
  await page.keyboard.press('Enter');
  await expect.poll(() => existsSync(`${desktop!.vnc.dir}/sleeping.txt`), { timeout: 5000 }).toBe(true);
  const sentBefore = (await desktopKeys(page)).length;
  await page.keyboard.press('Meta+c');
  // The prompt is back: a command typed now runs at once.
  await page.keyboard.type('touch interrupted.txt');
  await page.keyboard.press('Enter');
  await expect.poll(() => existsSync(`${desktop!.vnc.dir}/interrupted.txt`), { timeout: 3000 }).toBe(true);
  const sent = (await desktopKeys(page)).slice(sentBefore);
  expect(sent.some((key) => key.keysym === CONTROL_L && key.down)).toBe(true);
  expect(sent.some((key) => key.keysym === SUPER_L)).toBe(false);
});

test('on an Apple platform, a key pressed under Cmd is released with it', async ({ page }) => {
  await stubPlatform(page, 'MacIntel');
  await withPreferences(page, { cmd_as_ctrl: 'auto' });
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  // On by default on a Mac: Automatic, which is on in the desktop.
  expect((await keyboard(page)).cmdCtrl).toBe(true);
  await clickXterm(page);
  const sentBefore = (await desktopKeys(page)).length;
  // Meta down, c down, Meta up, and no c up: macOS's habit.
  await page.keyboard.down('Meta');
  await page.keyboard.down('c');
  await desktopInput(page).evaluate((input) => {
    input.dispatchEvent(new KeyboardEvent('keyup', { key: 'Meta', code: 'MetaLeft', bubbles: true, cancelable: true }));
  });
  const sent = (await desktopKeys(page)).slice(sentBefore).map((key) => [key.keysym, key.down]);
  expect(sent).toEqual([
    [CONTROL_L, true],
    [0x63, true],
    [0x63, false],
    [CONTROL_L, false],
  ]);
  // Playwright still holds both: let them go, which sends nothing more.
  await page.keyboard.up('c');
  await page.keyboard.up('Meta');
  expect((await desktopKeys(page)).slice(sentBefore)).toHaveLength(4);
});

test('full screen locks the keyboard, and the escape chord leaves it', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  // The session's actions (Agent, Files, Ask, Full screen, the Session menu), and its menu's keys
  // and Paste, its files, Pointer lock (the drawn cursor and pointer lock), the join link, Share a watch link,
  // Teach a skill, then Close.
  // Ask shows once the server says the policy allows it there.
  await expect(page.getByTestId('app-session-ask')).toBeVisible({ timeout: 15_000 });
  await expect(page.getByTestId('app-session-files')).toBeVisible();
  const toolbar = await page.getByTestId('app-session-toolbar').locator('button').evaluateAll((buttons) =>
    buttons.map((b) => (b as HTMLElement).dataset['testid']),
  );
  expect(toolbar).toEqual(['app-session-agent', 'app-session-files', 'app-session-ask', 'app-session-fullscreen', 'app-session-menu']);
  await page.getByTestId('app-session-menu').click();
  const items = await page
    .getByTestId('app-session-menu-list')
    .getByRole('menuitem')
    .evaluateAll((list) => list.map((b) => (b as HTMLElement).dataset['testid']));
  expect(items).toEqual(['app-session-menu-ctrl-alt-del', 'app-session-menu-win', 'app-session-menu-alt-tab', 'app-session-menu-paste', 'app-session-menu-upload', 'app-session-menu-download', 'app-session-menu-pointer-lock', 'app-session-menu-copy-link', 'app-session-menu-share', 'app-session-menu-teach', 'app-session-close']);
  await page.keyboard.press('Escape');
  const button = page.getByTestId('app-session-fullscreen');
  await expect(button).toHaveText('Full screen');
  // The element itself goes full screen.
  const full = page.locator('[data-testid="app-session-desktop"]:fullscreen');
  await expect(full).toHaveCount(0);
  await button.click();
  await expect.poll(async () => (await keyboard(page)).fullscreen).toBe(true);
  expect((await keyboard(page)).lock).toBe('keyboard');
  await expect(full).toHaveCount(1);
  // The desktop has the keyboard: Escape goes to it, and full screen stays.
  await expect(desktopInput(page)).toBeFocused();
  await page.keyboard.press('Escape');
  expect((await desktopKeys(page)).filter((key) => key.down).at(-1)?.keysym).toBe(ESCAPE);
  expect((await keyboard(page)).fullscreen).toBe(true);
  // The escape chord leaves full screen, unlocks, and gives the toolbar's first button focus.
  await page.keyboard.press('Control+Alt+Shift+Enter');
  await expect.poll(async () => (await keyboard(page)).fullscreen).toBe(false);
  expect((await keyboard(page)).lock).toBeNull();
  await expect(full).toHaveCount(0);
  await expect(button).toHaveText('Full screen');
  await expect.poll(() => focused(page)).toBe('app-session-fullscreen');
  // The chord leaves full screen wherever focus is: here after the desktop has let go of it, to
  // the page's body. In full screen the element is all there is to click, so the text
  // field lets go of it itself.
  await button.click();
  await expect.poll(async () => (await keyboard(page)).fullscreen).toBe(true);
  await desktopInput(page).evaluate((el) => (el as HTMLElement).blur());
  await expect(page.locator('body')).toBeFocused();
  await page.keyboard.press('Control+Alt+Shift+Enter');
  await expect.poll(async () => (await keyboard(page)).fullscreen).toBe(false);
  expect((await keyboard(page)).lock).toBeNull();
  await expect(button).toHaveText('Full screen');
  await expect.poll(() => focused(page)).toBe('app-session-fullscreen');
});

test('the Paste button sends the local clipboard, then Shift+Insert', async ({ page, context }) => {
  await grantClipboard(context);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const text = `pastedbybutton${Date.now()}`;
  await setLocalClipboard(page, text);
  await clickXterm(page);
  // xterm asks the selection's owner for the text, and types it when the answer comes, which can
  // be after keys pressed later: so the paste goes to a `cat` already running, and each Enter
  // writes what has arrived so far as a line (as desktop-clipboard.spec.ts does).
  await typeKeys(page, 'cat > pasted.txt');
  await page.keyboard.press('Enter');
  const sentBefore = (await desktopKeys(page)).length;
  expect((await desktopClipboard(page)).sent).toBe(0);
  await choose(page, 'paste');
  await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(text);
  expect((await desktopClipboard(page)).sent).toBe(1);
  await expect(desktopInput(page)).toBeFocused();
  // Shift+Insert, pressed and released after the Text.
  const sent = (await desktopKeys(page)).slice(sentBefore).map((key) => [key.keysym, key.down]);
  expect(sent).toEqual([
    [SHIFT_L, true],
    [INSERT, true],
    [INSERT, false],
    [SHIFT_L, false],
  ]);
  // The xterm's line holds it.
  const file = path.join(v.dir, 'pasted.txt');
  await expect
    .poll(
      async () => {
        await page.keyboard.press('Enter');
        return existsSync(file) ? readFileSync(file, 'utf8').trim() : null;
      },
      { timeout: 3000 },
    )
    .toBe(text);
  await page.keyboard.press('Control+D');
});

test('without clipboard permission the Paste button says so and sends nothing', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  const sentBefore = (await desktopKeys(page)).length;
  await choose(page, 'paste');
  await expect(toasts(page, 'paste').locator('.ds-toast-text')).toHaveText('Blocked: the browser didn’t let the page read your clipboard');
  expect((await desktopClipboard(page)).sent).toBe(0);
  expect(await desktopKeys(page)).toHaveLength(sentBefore);
});
