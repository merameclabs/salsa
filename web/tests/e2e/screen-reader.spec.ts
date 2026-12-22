import { type Page, expect, test } from '@playwright/test';

import { hookOf, openAppShell, screenText, typeLine } from './app-helpers.ts';
import { PROMPT, lastLine } from './helpers.ts';

// Screen-reader mode: a toggle remembered across reloads, a mirror
// of the terminal's rows, and a live region that announces new output once. In the app:
// the toggle is the session menu's Screen reader mode, the mirror and the
// live region are in the element's shadow root, and what a reload remembers is the person's
// preference (Preferences, "Screen-reader mode in new terminals").

function mirror(page: Page): Promise<string[]> {
  return page.getByTestId('sr-rows').getByRole('listitem').allTextContents();
}

function announcements(page: Page): Promise<string[]> {
  return page.getByTestId('sr-live').locator('p').allTextContents();
}

/** The session menu's Screen reader mode, checked or not, read with the menu open. */
async function menuChecked(page: Page): Promise<string | null> {
  await page.getByTestId('app-session-menu').click();
  const checked = await page.getByTestId('app-session-menu-screen-reader').getAttribute('aria-checked');
  await page.keyboard.press('Escape');
  return checked;
}

async function turnOn(page: Page): Promise<void> {
  expect(await menuChecked(page)).toBe('false');
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-menu-screen-reader').click();
  await expect(page.getByTestId('app-session-terminal')).toHaveAttribute('screen-reader', '');
  expect(await menuChecked(page)).toBe('true');
}

/** Waits until the mirror lists exactly the terminal's rows. */
async function mirrorMatches(page: Page): Promise<void> {
  await expect
    .poll(async () => {
      const [ours, theirs] = [await mirror(page), (await hookOf(page).terminalSnapshot()).lines];
      return JSON.stringify(ours) === JSON.stringify(theirs) ? 'same' : `mirror ${JSON.stringify(ours)}\nrows ${JSON.stringify(theirs)}`;
    })
    .toBe('same');
}

test('screen-reader mode is off until the user turns it on', async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, 'echo quiet-$((6*7))');
  await expect.poll(() => screenText(page)).toMatch(/^quiet-42$/m);
  await page.waitForTimeout(300);
  expect(await mirror(page)).toEqual([]);
  expect(await announcements(page)).toEqual([]);
  const canvas = page.getByTestId('app-session-terminal').locator('canvas').first();
  await expect(canvas).not.toHaveAttribute('aria-hidden', 'true');
  await turnOn(page);
  await expect(page.getByTestId('sr-live')).toHaveAttribute('aria-live', 'polite');
  await expect(canvas).toHaveAttribute('aria-hidden', 'true');
  // What a reload remembers is the person's preference: with it on (this page's answer to
  // preferences_get, since the `--dev` server's one user is every test's), a new terminal starts
  // in the mode.
  await page.route('**/api/v1/me/preferences', async (route) => {
    const response = await route.fetch();
    const body = (await response.json()) as { preferences: Record<string, unknown> };
    await route.fulfill({ response, json: { ...body, preferences: { ...body.preferences, screen_reader: true } } });
  });
  await page.reload();
  await expect(page.getByTestId('app-session-terminal')).toHaveAttribute('screen-reader', '');
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  expect(await menuChecked(page)).toBe('true');
});

test('screen-reader mirror rows match the terminal', async ({ page }) => {
  await openAppShell(page);
  await turnOn(page);
  await typeLine(page, 'echo mirror-$((6*7)); seq 1 3');
  await expect.poll(() => screenText(page)).toMatch(/^mirror-42$/m);
  await mirrorMatches(page);
  expect(await mirror(page)).toContain('mirror-42');
});

test('screen-reader live region announces new output once', async ({ page }) => {
  await openAppShell(page);
  await turnOn(page);
  await typeLine(page, 'echo salsa-$((6*7))');
  await expect.poll(async () => (await announcements(page)).join('\n')).toContain('salsa-42');
  // Let any later announcement arrive, then count.
  await expect.poll(async () => lastLine(await screenText(page))).toBe(PROMPT);
  await page.waitForTimeout(300);
  const said = await announcements(page);
  expect(said.join('\n').split('salsa-42').length - 1, JSON.stringify(said)).toBe(1);
  expect(said.filter((a) => a.includes('echo salsa-')), JSON.stringify(said)).toEqual([]);
});

test('screen-reader mirror follows the alternate screen', async ({ page }) => {
  await openAppShell(page);
  await turnOn(page);
  await typeLine(page, 'less /etc/services');
  await expect.poll(async () => (await hookOf(page).terminalSnapshot()).alt_screen).toBe(true);
  await mirrorMatches(page);
  await page.keyboard.press('q');
  await expect.poll(async () => (await hookOf(page).terminalSnapshot()).alt_screen).toBe(false);
  await mirrorMatches(page);
});
