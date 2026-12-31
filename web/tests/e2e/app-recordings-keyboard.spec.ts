// Recordings from the keyboard alone, in the dark theme, at a
// tablet's 768 × 1024, on the `--dev` server: Recordings from the banner, the filters, a recording's
// link, Play, the position's arrows, Speed 4× and Download, every step `page.keyboard` once its
// recording is made. Each control the walk stops on shows its focus ring, and no route scrolls
// sideways.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, headingFocused, noSidewaysScroll, tabTo, withTheme } from './app-helpers.ts';
import { recordTerminal } from './app-recordings-helpers.ts';

function player(page: Page): Promise<{ state: string; position: number; speed: number }> {
  return page.getByTestId('app-player-element').evaluate((e) => {
    const p = e as unknown as { state: string; position: number; speed: number };
    return { state: p.state, position: p.position, speed: p.speed };
  });
}

test('a recording is found, played, sought and its speed changed with the keyboard alone, at a tablet\'s width @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 768, height: 1024 } });
  const page = await context.newPage();
  const { id } = await recordTerminal(page);
  await withTheme(page, 'dark');
  await page.goto(appUrl());
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(page.getByTestId('app-home')).toBeVisible();
  await headingFocused(page);
  const keys = page.keyboard;

  // Recordings from the banner, by Shift+Tab from home's heading.
  await tabTo(page, 'app-nav-recordings', true);
  await keys.press('Enter');
  await expect(page.getByTestId('app-recordings')).toBeVisible();
  await headingFocused(page);
  await expect(page.getByTestId('app-nav-recordings')).toHaveAttribute('aria-current', 'page');
  await noSidewaysScroll(page);

  // The filters: Terminal; More filters, opened with Enter, for dev-ssh; Find.
  await tabTo(page, 'app-recordings-kind');
  await keys.press('ArrowDown');
  await expect(page.getByTestId('app-recordings-kind')).toHaveValue('terminal');
  await tabTo(page, 'app-recordings-more');
  await keys.press('Enter');
  await tabTo(page, 'app-recordings-target');
  await keys.type('dev-ssh');
  await tabTo(page, 'app-recordings-find', true);
  await keys.press('Enter');
  await expect(page).toHaveURL(appUrl('recordings?target=dev-ssh&kind=terminal'));
  await expect(page.getByTestId(`salsa-recording-${id}`)).toBeVisible();
  await noSidewaysScroll(page);

  // Its link: the recording's page.
  await tabTo(page, `salsa-recording-${id}`);
  await keys.press('Enter');
  await expect(page.getByTestId('app-recording')).toBeVisible();
  await headingFocused(page);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await noSidewaysScroll(page);

  // Play to Ended; the position's arrows move it back, paused.
  await tabTo(page, 'app-player-toggle');
  await keys.press('Enter');
  await expect(page.getByTestId('app-player-state')).toHaveText(/Playing|Ended/);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await tabTo(page, 'app-player-seek');
  const end = (await player(page)).position;
  await keys.press('Home');
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
  expect((await player(page)).position).toBe(0);
  await keys.press('ArrowRight');
  await expect.poll(async () => (await player(page)).position).toBe(Math.min(1000, end));
  await keys.press('End');
  await expect.poll(async () => (await player(page)).position).toBe(end);
  // Speed 4×: from 1×, two steps down the select.
  await tabTo(page, 'app-player-speed', true);
  await keys.press('ArrowDown');
  await keys.press('ArrowDown');
  await expect(page.getByTestId('app-player-speed')).toHaveValue('4');
  expect((await player(page)).speed).toBe(4);
  // Download.
  await tabTo(page, 'app-player-download');
  const saved = page.waitForEvent('download');
  await keys.press('Enter');
  expect((await saved).suggestedFilename()).toBe(`${id}.cast`);
  await noSidewaysScroll(page);
  await context.close();
});
