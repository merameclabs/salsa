// The workspace from the keyboard alone, in the dark theme, at a
// tablet's 768 × 1024, on the `--dev` server. Every step is `page.keyboard`: two sessions opened
// from home, the escape chord, the tab list's arrows and Enter, the Session menu and Details, and
// the preferences opened and saved (no change). Every control the walk reaches shows its focus
// ring, and no route scrolls sideways.

import { existsSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, focusLog, focused, headingFocused, noSidewaysScroll, panel, panelOpen, panelStatus, recordFocus, ringed, sessionLines, withTheme } from './app-helpers.ts';
import { type Desktop, desktopFor, env, x11 } from './desktop-helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Presses `key` until the control `testId` has the focus (at most `limit` times). */
async function pressTo(page: Page, key: string, testId: string, limit = 30): Promise<void> {
  for (let k = 0; k < limit; k += 1) {
    if ((await focused(page)) === testId) return;
    await page.keyboard.press(key);
  }
  expect(await focused(page), `${key} never reached ${testId}`).toBe(testId);
}

/** From home's heading: the search, `name` typed, its link, Enter. */
async function openByKeys(page: Page, name: string): Promise<void> {
  await headingFocused(page);
  await pressTo(page, 'Tab', 'salsa-targets-search');
  await ringed(page);
  await page.keyboard.type(name);
  await expect(page.getByTestId(`salsa-target-${name}`)).toBeVisible();
  await pressTo(page, 'Tab', `salsa-target-${name}`);
  await ringed(page);
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-session-target')).toHaveText(name);
}

test("two sessions switched, the session menu used and the preferences saved with the keyboard alone, at a tablet's width @app", async ({ browser }) => {
  test.setTimeout(90_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 768, height: 1024 } });
  const page = await context.newPage();
  // This walk has failed a few times in whole-suite runs only: a toolbar control lost the focus
  // with no key to move it. The focus log says what took it.
  await recordFocus(page);
  await withTheme(page, 'dark');
  const keys = page.keyboard;
  try {
    await page.goto(appUrl());
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
    await expect(page.getByTestId('salsa-targets-list')).toBeVisible();

    // dev-ssh from home: open, the keyboard in it.
    await openByKeys(page, 'dev-ssh');
    const ssh = panel(page, 'dev-ssh');
    await panelOpen(ssh);
    await expect.poll(() => focused(page)).toBe('app-session-terminal');
    await noSidewaysScroll(page);
    const sshId = (await panelStatus(ssh)).session!;

    // The chord, then back along the page to the banner's Targets, and the vnc desktop from home.
    await keys.press('Control+Alt+Shift+Enter');
    await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();
    await ringed(page);
    await pressTo(page, 'Shift+Tab', 'app-nav-targets');
    await ringed(page);
    await keys.press('Enter');
    await expect(page.getByTestId('app-home')).toBeVisible();
    await expect(page.getByTestId('app-nav-sessions')).toHaveText('Sessions (1)');
    await openByKeys(page, desktop.target);
    const vnc = panel(page, desktop.target);
    await panelOpen(vnc);
    await expect.poll(() => focused(page)).toBe('app-session-desktop');
    await noSidewaysScroll(page);

    // The chord in the desktop; Shift+Tab past Ask, Files and Agent to its tab; ArrowLeft to dev-ssh;
    // Enter gives it the keyboard, and it takes keys.
    await expect(vnc.getByTestId('app-session-ask')).toBeVisible({ timeout: 15_000 });
    await keys.press('Control+Alt+Shift+Enter');
    await expect(vnc.getByTestId('app-session-fullscreen')).toBeFocused();
    await keys.press('Shift+Tab');
    await expect(vnc.getByTestId('app-session-ask')).toBeFocused();
    await keys.press('Shift+Tab');
    await expect(vnc.getByTestId('app-session-files')).toBeFocused();
    await ringed(page);
    await keys.press('Shift+Tab');
    await expect(vnc.getByTestId('app-session-agent')).toBeFocused();
    await keys.press('Shift+Tab');
    await expect(page.getByTestId(`app-tab-${desktop.target}`)).toBeFocused();
    await ringed(page);
    await keys.press('ArrowLeft');
    await expect(page.getByTestId('app-tab-dev-ssh')).toBeFocused();
    await expect(page.getByTestId('app-tab-dev-ssh')).toHaveAttribute('aria-selected', 'true');
    await expect(ssh).toBeVisible();
    await keys.press('Enter');
    await expect.poll(() => focused(page)).toBe('app-session-terminal');
    await keys.type(`printf 'keys-%s\\n' $((7*6))`);
    await keys.press('Enter');
    await expect.poll(() => sessionLines(page, sshId), { timeout: 10_000 }).toContain('\nkeys-42');

    // The Session menu: Tab from Full screen goes to it; it opens, its items move, Escape closes
    // it; then its Details shows the panel.
    await keys.press('Control+Alt+Shift+Enter');
    await expect(ssh.getByTestId('app-session-fullscreen')).toBeFocused();
    await keys.press('Tab');
    const menu = ssh.getByTestId('app-session-menu');
    await expect(menu).toBeFocused();
    await ringed(page);
    await keys.press('Enter');
    // First is Upload: dev-ssh's own terminal moves files (it, and Download, are the menu's
    // first group, what goes to the computer); then how the screen shows, Screen reader mode.
    await expect(ssh.getByTestId('app-session-menu-upload')).toBeFocused();
    await ringed(page);
    await keys.press('ArrowDown');
    await expect(ssh.getByTestId('app-session-menu-download')).toBeFocused();
    await keys.press('ArrowDown');
    await expect(ssh.getByTestId('app-session-menu-screen-reader')).toBeFocused();
    await keys.press('Escape');
    await expect(menu).toBeFocused();
    await keys.press('ArrowUp');
    await expect(ssh.getByTestId('app-session-close')).toBeFocused();
    await keys.press('ArrowUp');
    const details = ssh.getByTestId('app-session-details');
    await expect(details).toBeFocused();
    await ringed(page);
    await keys.press('Enter');
    await expect(menu).toBeFocused();
    await expect(details).toHaveAttribute('aria-checked', 'true');
    await expect(ssh.getByTestId('app-session-details-panel')).toBeVisible();
    await expect(ssh.getByTestId('app-details-transport')).toHaveText(/^(WebTransport|WSS)$/);
    await noSidewaysScroll(page);

    // The preferences, from the user's menu: its last item but one in --dev, above the
    // third-party notices; saved by keys, unchanged.
    await pressTo(page, 'Shift+Tab', 'app-user-menu');
    await keys.press('ArrowUp');
    await expect(page.getByTestId('app-menu-licences')).toBeFocused();
    await keys.press('ArrowUp');
    await expect(page.getByTestId('app-menu-preferences')).toBeFocused();
    await ringed(page);
    await keys.press('Enter');
    await expect(page.getByTestId('app-prefs-form')).toBeVisible();
    await headingFocused(page);
    await noSidewaysScroll(page);
    await pressTo(page, 'Tab', 'app-prefs-chord-change');
    await ringed(page);
    await pressTo(page, 'Tab', 'app-prefs-save');
    await ringed(page);
    await keys.press('Enter');
    await expect(page.getByTestId('app-prefs-status')).toHaveText('Saved');
    await expect(page.getByTestId('app-prefs-chord')).toHaveValue('Ctrl+Alt+Shift+Enter');

    // Back to the sessions by the banner's link, by keys: the selected tab's session, with the
    // keyboard in it; the vnc desktop takes keys after its tab is chosen by the arrows.
    await pressTo(page, 'Shift+Tab', 'app-nav-sessions');
    await keys.press('Enter');
    await expect(ssh).toBeVisible();
    await expect.poll(() => focused(page)).toBe('app-session-terminal');
    await keys.press('Control+Alt+Shift+Enter');
    await keys.press('Shift+Tab');
    await expect(ssh.getByTestId('app-session-files')).toBeFocused();
    await keys.press('Shift+Tab');
    await expect(ssh.getByTestId('app-session-agent')).toBeFocused();
    await keys.press('Shift+Tab');
    await expect(page.getByTestId('app-tab-dev-ssh')).toBeFocused();
    await keys.press('ArrowRight');
    await expect(vnc).toBeVisible();
    await keys.press('Enter');
    await expect.poll(() => focused(page)).toBe('app-session-desktop');
    const marker = `wskeys${Date.now()}`;
    // Keys reach the xterm under the X pointer (put there on the testenv's display: the walk itself
    // has no mouse).
    x11(v, 'xdotool', ['mousemove', '200', '100']);
    await keys.type(`touch ${marker}`);
    await keys.press('Enter');
    await expect.poll(() => existsSync(path.join(v.dir, marker)), { timeout: 5000 }).toBe(true);
  } catch (e) {
    const log = await focusLog(page);
    console.log(`app-workspace-keyboard: the focus, as it moved:\n${log}`);
    await test.info().attach('focus-log', { body: log, contentType: 'text/plain' });
    throw e;
  } finally {
    await context.close();
  }
});
