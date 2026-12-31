// The person's preferences, kept by the server,
// on the login server. They follow the person to a new sign-in; open sessions follow the escape
// chord at once; a stale save is refused, and Reload shows the other change.
//
// The e2e servers' users are shared across parallel workers and repeats: each test here signs in
// as its own user for `test.info().repeatEachIndex`, and puts the defaults
// back at its end. No other test changes a preference.
//
// `palette_key` (on by default) turned off, Ctrl+K on
// home is the browser's (the app doesn't take it, and the palette stays shut) and the navigation's
// Search still opens the palette, its key no longer named; on again, Ctrl+K opens it. Its user is
// uma, vic or wes, granted nothing: home with no targets is enough.

import { type Browser, type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, expectTitle, focused, headingFocused, openPreferences, panel, panelElement, panelOpen } from './app-helpers.ts';
import { loginUrl } from './helpers.ts';

/** The users of each test, by `repeatEachIndex`. */
const KEPT = ['henry', 'iris', 'jack'] as const;
const STALE = ['kate', 'liam', 'mona'] as const;
const KEY = ['uma', 'vic', 'wes'] as const;

/** This repeat's user of `users`. */
function userOf(users: readonly string[]): string {
  const name = users[test.info().repeatEachIndex % users.length]!;
  return `${name}@example.test`;
}

/** The schema's defaults. */
const DEFAULTS = { escape_chord: 'Ctrl+Alt+Shift+Enter', keyboard_layout: 'auto', cmd_as_ctrl: 'auto', muted: false, screen_reader: false, recent_targets: true,
  notify: ['confirm', 'reply', 'request', 'failed', 'ended'],
  palette_key: true,
  input_takes_over: true };

/** Puts the defaults back for the page's user, as the app's own page would write them (same
 * origin, `If-Match: *`). */
async function putDefaults(page: Page): Promise<void> {
  const status = await page.evaluate(async (body) => {
    const response = await fetch('/api/v1/me/preferences', {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json', 'If-Match': '*' },
      body: JSON.stringify(body),
    });
    return response.status;
  }, DEFAULTS);
  expect(status).toBe(200);
}

/** Signs in as `email` in a new context, at the preferences. */
async function preferencesAs(browser: Browser, email: string): Promise<Page> {
  const page = await appSignedIn(browser, email, 'preferences');
  await expect(page.getByTestId('app-prefs-form')).toBeVisible();
  return page;
}

/** Captures a new chord with Change. */
async function setChord(page: Page, keys: string, label: string): Promise<void> {
  await page.getByTestId('app-prefs-chord-change').click();
  // A key alone, or with one modifier, isn't a chord: the view says so and keeps waiting.
  await page.keyboard.press('Control+KeyK');
  await expect(page.getByTestId('app-prefs-chord-error')).toHaveText('Use two or more of Ctrl, Alt, Shift and Meta with one key');
  // Said once, as the field's error (announced), and tied to the field.
  await expect(page.getByText('Use two or more of Ctrl, Alt, Shift and Meta with one key')).toHaveCount(1);
  await expect(page.getByTestId('app-prefs-chord-error')).toHaveAttribute('role', 'alert');
  await expect(page.getByTestId('app-prefs-chord')).toHaveAttribute('aria-invalid', 'true');
  await page.keyboard.press(keys);
  await expect(page.getByTestId('app-prefs-chord')).toHaveValue(label);
  await expect(page.getByTestId('app-prefs-chord-error')).toHaveCount(0);
}

test('preferences are kept by the server across a new sign-in, and open sessions follow the escape chord @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const email = userOf(KEPT);
  const page = await preferencesAs(browser, email);
  try {
    await expect(page.locator('main h1')).toHaveText('Preferences');
    await expectTitle(page, 'Preferences · Salsa');
    // Four short groups, each under its heading.
    await expect(page.getByTestId('app-prefs-form').getByRole('heading', { level: 2 })).toHaveText(['Keyboard', 'Sessions', 'Home', 'Runs']);
    // The defaults, from the schema.
    await expect(page.getByTestId('app-prefs-chord')).toHaveValue('Ctrl+Alt+Shift+Enter');
    await expect(page.getByTestId('app-prefs-chord')).toHaveAccessibleDescription('The escape chord: it takes the keyboard back from a session. Ctrl+Alt with a letter is AltGr on many keyboards: add Shift or Meta.');
    await expect(page.getByTestId('app-prefs-layout')).toHaveValue('auto');
    await expect(page.getByTestId('app-prefs-cmd-ctrl-auto')).toBeChecked();
    await expect(page.getByTestId('app-prefs-palette-key-on')).toBeChecked();
    await expect(page.getByTestId('app-prefs-hand-on')).toBeChecked();
    // Escape alone cancels a capture.
    await page.getByTestId('app-prefs-chord-change').click();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('app-prefs-chord')).toHaveValue('Ctrl+Alt+Shift+Enter');
    await expect(page.getByTestId('app-prefs-chord-change')).toBeFocused();

    // Ctrl+Alt+Shift+K, German, Cmd as Ctrl off, a click on an agent's desktop taking nothing:
    // saved.
    await setChord(page, 'Control+Alt+Shift+KeyK', 'Ctrl+Alt+Shift+K');
    await page.getByTestId('app-prefs-layout').selectOption('de');
    await page.getByTestId('app-prefs-cmd-ctrl-off').check();
    await page.getByTestId('app-prefs-hand-off').check();
    await page.getByTestId('app-prefs-save').click();
    await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');

    // A new context and sign-in shows them.
    const again = await preferencesAs(browser, email);
    await expect(again.getByTestId('app-prefs-chord')).toHaveValue('Ctrl+Alt+Shift+K');
    await expect(again.getByTestId('app-prefs-layout')).toHaveValue('de');
    await expect(again.getByTestId('app-prefs-cmd-ctrl-off')).toBeChecked();
    await expect(again.getByTestId('app-prefs-hand-off')).toBeChecked();

    // In dev-ssh, the hint names the new chord, which leaves; the old one no longer does.
    await again.getByTestId('app-nav-targets').click();
    await again.getByTestId('salsa-target-dev-ssh').click();
    const ssh = panel(again, 'dev-ssh');
    await panelOpen(ssh);
    await expect(ssh.getByTestId('app-session-hint')).toHaveText('Ctrl+Alt+Shift+K leaves the session');
    await expect.poll(() => focused(again)).toBe('app-session-terminal');
    await again.keyboard.press('Control+Alt+Shift+Enter');
    await again.waitForTimeout(300);
    expect(await focused(again)).toBe('app-session-terminal');
    await again.keyboard.press('Control+Alt+Shift+KeyK');
    await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();

    // A change saved while the tab is open: the open session follows it at once.
    await openPreferences(again);
    await setChord(again, 'Control+Shift+Digit1', 'Ctrl+Shift+1');
    await again.getByTestId('app-prefs-save').click();
    await expect(again.getByTestId('app-prefs-status')).toHaveText('Saved');
    await again.getByTestId('app-nav-sessions').click();
    await expect(ssh).toBeVisible();
    await expect(ssh.getByTestId('app-session-hint')).toHaveText('Ctrl+Shift+1 leaves the session');
    await panelElement(ssh).click();
    await again.keyboard.press('Control+Alt+Shift+KeyK');
    await again.waitForTimeout(300);
    expect(await focused(again)).toBe('app-session-terminal');
    await again.keyboard.press('Control+Shift+Digit1');
    await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();
    expect(await panelElement(ssh).evaluate((e) => (e as unknown as { escapeChord: string }).escapeChord)).toBe('Ctrl+Shift+Digit1');
    await ssh.getByTestId('app-session-menu').click();
    await ssh.getByTestId('app-session-close').click();
    await again.context().close();
  } finally {
    await putDefaults(page);
    await page.context().close();
  }
});

test('a stale save of the preferences is refused, and Reload shows the other change @app', async ({ browser }) => {
  test.setTimeout(60_000);
  const email = userOf(STALE);
  const first = await preferencesAs(browser, email);
  const second = await preferencesAs(browser, email);
  try {
    // The first saves French.
    await first.getByTestId('app-prefs-layout').selectOption('fr');
    await first.getByTestId('app-prefs-save').click();
    await expect(first.getByTestId('app-prefs-status')).toHaveText('Saved');
    // The second, loaded before it, saves Cmd as Ctrl on: refused as stale.
    await second.getByTestId('app-prefs-cmd-ctrl-on').check();
    await second.getByTestId('app-prefs-save').click();
    const stale = second.getByTestId('app-prefs-stale');
    await expect(stale).toBeVisible();
    await expect(stale).toHaveAttribute('role', 'alert');
    await expect(stale).toContainText('Your preferences changed elsewhere since this page loaded.');
    await expect(second.getByTestId('app-prefs-status')).toHaveText('');
    // Reload: the first's change, the second's edit dropped.
    // With the keyboard: the focus then at the form's first field, not the page's body.
    await second.getByTestId('app-prefs-reload').press('Enter');
    await expect(stale).toHaveCount(0);
    await expect(second.getByTestId('app-prefs-layout')).toHaveValue('fr');
    await expect(second.getByTestId('app-prefs-cmd-ctrl-auto')).toBeChecked();
    await expect(second.getByTestId('app-prefs-chord')).toBeFocused();
    // And now its save goes through.
    await second.getByTestId('app-prefs-cmd-ctrl-on').check();
    await second.getByTestId('app-prefs-save').click();
    await expect(second.getByTestId('app-prefs-status')).toHaveText('Saved');
  } finally {
    await putDefaults(first);
    await first.context().close();
    await second.context().close();
  }
});

/** Presses Ctrl+K and answers whether the app took it (prevented its default), as a listener on
 * the window, after the app's on the document, sees it. */
async function ctrlK(page: Page): Promise<boolean> {
  await page.evaluate(() => {
    const w = window as unknown as { ctrlK?: boolean[] };
    w.ctrlK = [];
    const seen = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.key.toLowerCase() !== 'k') return;
      w.ctrlK?.push(e.defaultPrevented);
      window.removeEventListener('keydown', seen);
    };
    window.addEventListener('keydown', seen);
  });
  await page.keyboard.press('Control+k');
  await expect.poll(() => page.evaluate(() => (window as unknown as { ctrlK: boolean[] }).ctrlK.length)).toBe(1);
  return page.evaluate(() => (window as unknown as { ctrlK: boolean[] }).ctrlK[0]!);
}

test('with Ctrl+K turned off in Preferences, the key on home is the browser’s and Search opens the palette; on again, Ctrl+K does @app', async ({ browser }) => {
  test.setTimeout(60_000);
  const email = userOf(KEY);
  const page = await preferencesAs(browser, email);
  const palette = page.getByTestId('app-palette');
  const search = page.getByTestId('app-nav-search');
  const key = page.getByTestId('app-nav-search-key');
  try {
    // On by default, and the button names the key.
    await expect(page.getByRole('group', { name: 'Ctrl+K opens the search' })).toBeVisible();
    await expect(page.getByTestId('app-prefs-palette-key-on')).toBeChecked();
    await expect(search).toHaveAttribute('aria-keyshortcuts', 'Control+K');
    await expect(key).toHaveText('Ctrl K');

    // Its validation: a value that isn't a boolean is refused at its pointer.
    const refused = await page.evaluate(async (body) => {
      const response = await fetch('/api/v1/me/preferences', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json', 'If-Match': '*' },
        body: JSON.stringify({ ...body, palette_key: 'off' }),
      });
      return { status: response.status, names: ((await response.json()) as { errors: { name: string }[] }).errors.map((e) => e.name) };
    }, DEFAULTS);
    expect(refused).toEqual({ status: 400, names: ['/palette_key'] });

    // Off, saved.
    await page.getByTestId('app-prefs-palette-key-off').check();
    await page.getByTestId('app-prefs-save').click();
    await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');
    await expect(search).not.toHaveAttribute('aria-keyshortcuts', /./);
    await expect(key).toHaveCount(0);

    // On home, after a reload (the server's preferences, read again): Ctrl+K isn't the app's.
    await page.goto(appUrl('', loginUrl()));
    await headingFocused(page);
    await expect(key).toHaveCount(0);
    await expect(search).not.toHaveAttribute('aria-keyshortcuts', /./);
    expect(await ctrlK(page)).toBe(false);
    await expect(palette).toHaveCount(0);
    await headingFocused(page);
    // The navigation's Search still opens it; Escape gives the focus back.
    await search.click();
    await expect(palette).toBeVisible();
    await expect(page.getByTestId('app-palette-field')).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(palette).toBeHidden();
    await expect(search).toBeFocused();
    // Ctrl+K in the open palette doesn't close it either: the key isn't the app's anywhere.
    await search.click();
    await expect(page.getByTestId('app-palette-field')).toBeFocused();
    expect(await ctrlK(page)).toBe(false);
    await expect(palette).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(palette).toBeHidden();

    // On again: Ctrl+K on home opens the palette.
    await openPreferences(page);
    await expect(page.getByTestId('app-prefs-palette-key-off')).toBeChecked();
    await page.getByTestId('app-prefs-palette-key-on').check();
    await page.getByTestId('app-prefs-save').click();
    await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');
    await page.getByTestId('app-nav-targets').click();
    await headingFocused(page);
    await expect(search).toHaveAttribute('aria-keyshortcuts', 'Control+K');
    await expect(key).toHaveText('Ctrl K');
    expect(await ctrlK(page)).toBe(true);
    await expect(palette).toBeVisible();
    await expect(page.getByTestId('app-palette-field')).toBeFocused();
  } finally {
    await putDefaults(page);
    await page.context().close();
  }
});
