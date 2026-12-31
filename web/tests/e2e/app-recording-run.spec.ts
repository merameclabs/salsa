// What a run did, for a person who comes back once it ended, on the --dev server with the fake
// provider: Steps on its row in Runs opens the session's recording with the run's steps beside it
// (what it did, what the person confirmed and declined, how it ended), each with its time, a link
// that shows that moment in the recording. No session opens on the target. axe finds nothing on the
// page in either theme.
//
// The target, the provider and the run are the test's own, and the page sees only them.

import { expect, test } from '@playwright/test';

import { appUrl, axeViolations, themed, withTheme } from './app-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { recordingState } from './app-recordings-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desk: Desktop | null = null;
let vendor: Vendor | null = null;
const provider = providerName();
test.afterEach(async ({ page }) => {
  if (desk !== null) await stopRunsOn(page, new Set([desk.target]));
  await removeProvider(page, provider);
  vendor?.stop();
  await desk?.done();
  desk = null;
  vendor = null;
});

test("an ended run's steps are beside its recording, and each step's time shows that moment @app", async ({ browser }) => {
  test.setTimeout(150_000);
  const page = await themed(browser, 'light');
  desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  vendor = await startVendor(['say', 'I press OK.', 'click', 300, 200, 'say', 'And Delete.', 'click', 100, 100, 'say', 'The invoice is filed.', 'done']);
  await setUpProvider(page, provider, vendor);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target: desk.target, provider, task: 'File the invoice' } });
  expect(r.status(), await r.text()).toBe(201);
  const { id } = (await r.json()) as { id: string };
  await onlyRunsOn(page, new Set([desk.target]), new Set([provider]));

  await page.goto(appUrl('runs'));
  const row = page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
  await expect(row.getByTestId('app-runs-run-held')).toBeVisible({ timeout: 30_000 });
  // A while into the recording, so that a step's moment isn't its start.
  await page.waitForTimeout(3000);
  await row.getByTestId('app-runs-run-confirm').click();
  await expect(row.getByTestId('app-runs-run-held')).toContainText('100,100', { timeout: 30_000 });
  await row.getByTestId('app-runs-run-decline').click();
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Done', { timeout: 30_000 });
  const steps = row.getByTestId('app-runs-run-open');
  await expect(steps).toHaveAccessibleName(`Steps of the run “File the invoice” on ${desk.target}, with its recording`);
  const recording = /recordings\/(s-[0-9a-f]{24})\?run=/.exec((await steps.getAttribute('href')) ?? '')?.[1] ?? '';
  await recordingState(page, recording, 'complete');
  // The length the page is told may be behind what is stored: the end is that of what the player read.
  const api = `${salsaUrl()}/api/v1/recordings/${recording}`;
  const told = { ...((await (await page.request.get(api)).json()) as { duration_ms: number }), duration_ms: 1 };
  await page.route(`**/api/v1/recordings/${recording}`, (r) => r.fulfill({ json: told }));
  await steps.click();

  const run = page.getByTestId('app-recording-run');
  await expect(run.getByTestId('salsa-agent-step-model').last()).toContainText('The invoice is filed.', { timeout: 30_000 });
  await expect(run.getByTestId('salsa-agent-step-decided')).toHaveText([/^\d\d?:\d\d:\d\d [AP]M You confirmed it\.$/, /^\d\d?:\d\d:\d\d [AP]M You declined it\.$/]);
  await expect(run.getByTestId('salsa-agent-again')).toBeHidden();
  const time = page.getByTestId('app-player-time');
  await expect(page.getByTestId('app-player-toggle')).toBeEnabled({ timeout: 30_000 });
  // At its start, ready to play, of its whole length.
  await expect(time).toHaveText(/^0:00 \/ (?!0:00)\d+:\d\d$/);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready');
  // The page, top to bottom: the recording's details in one line, the player, and under it the
  // calls folded away (the steps beside say them in words) and that it verifies. The steps say how
  // the run ended: the complete recording's state is no second pill.
  const details = page.getByTestId('app-recording-details');
  const played = page.locator('.recording-played');
  await expect(details).toContainText('Desktop');
  await expect(details.locator('.ds-pill')).toHaveCount(0);
  expect((await details.boundingBox())!.height).toBeLessThan(40);
  expect((await details.boundingBox())!.y).toBeLessThan((await played.boundingBox())!.y);
  const verified = page.getByTestId('app-recording-verification');
  await expect(verified).toHaveAttribute('data-ok', 'true');
  expect((await verified.boundingBox())!.y).toBeGreaterThan((await page.getByTestId('app-player-controls').boundingBox())!.y);
  const calls = page.getByTestId('app-recording-calls-summary');
  await expect(calls).toHaveText(/^Actions and marks \(\d+\)$/);
  await expect(page.getByTestId('app-recording-calls')).toBeHidden();
  await calls.click();
  await expect(page.getByTestId('app-recording-call').first()).toBeVisible();
  await calls.click();
  // Its video too.
  await page.getByRole('tab', { name: 'Video' }).click();
  const video = page.getByTestId('app-video-element');
  // At its start too, once made: -1 until it has a length.
  await expect.poll(() => video.evaluate((v) => ((v as HTMLVideoElement).duration > 0 ? (v as HTMLVideoElement).currentTime : -1)), { timeout: 60_000 }).toBe(0);
  await page.getByRole('tab', { name: 'Exact replay' }).click();
  await expect(page.getByTestId('app-player-toggle')).toBeEnabled({ timeout: 30_000 });
  await page.getByTestId('app-player-seek').press('Home');
  await expect(time).toHaveText(/^0:00 /);

  // The decline, after the wait: the player goes there, and the focus stays on the step's time.
  const moment = run.getByTestId('salsa-agent-step-decided').last().getByTestId('salsa-agent-moment');
  // Its time in the recording, a second early (LEAD_MS), however long the run took to come to it.
  const { started_at } = (await (await page.request.get(api)).json()) as { started_at: string };
  const into = Math.floor((Number(/[?&]at=(\d+)/.exec((await moment.getAttribute('href')) ?? '')?.[1]) - Date.parse(started_at)) / 1000) - 1;
  expect(into).toBeGreaterThanOrEqual(2);
  const shown = new RegExp(`^${Math.floor(into / 60)}:${String(into % 60).padStart(2, '0')} `);
  await moment.click();
  await expect(time).toHaveText(shown);
  await expect(moment).toBeFocused();
  // The person looks elsewhere in it, then asks for the same moment again.
  await page.getByTestId('app-player-seek').press('Home');
  await expect(time).toHaveText(/^0:00 /);
  await moment.click();
  await expect(time).toHaveText(shown);
  // The address names the moment: loaded again, it is shown.
  await page.reload();
  await expect(time).toHaveText(shown, { timeout: 30_000 });

  // On a phone what the run did comes first, and a step's time brings the player to it.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await expect(run.getByTestId('salsa-agent-step-ended')).toBeVisible({ timeout: 30_000 });
  const toggle = page.getByTestId('app-player-toggle');
  await expect(toggle).toBeEnabled({ timeout: 30_000 });
  expect((await run.boundingBox())!.y).toBeLessThan((await page.locator('.recording-played').boundingBox())!.y);
  // The player's bar there is two lines: the position with the time, then Play and the rest.
  const line = async (id: string) => {
    const box = (await page.getByTestId(id).boundingBox())!;
    return box.y + box.height / 2;
  };
  expect(Math.abs((await line('app-player-seek')) - (await line('app-player-time')))).toBeLessThan(3);
  expect(Math.abs((await line('app-player-toggle')) - (await line('app-player-fullscreen')))).toBeLessThan(3);
  expect(Math.abs((await line('app-player-toggle')) - (await line('app-player-zoom')))).toBeLessThan(3);
  expect(await line('app-player-toggle')).toBeGreaterThan(await line('app-player-seek'));
  await page.evaluate(() => scrollTo(0, 0));
  await moment.click();
  await expect(toggle).toBeInViewport({ ratio: 1 });
  await expect(moment).toBeFocused();
  await page.setViewportSize({ width: 1280, height: 800 });

  for (const theme of ['light', 'dark'] as const) {
    await withTheme(page, theme);
    await page.reload();
    await expect(run.getByTestId('salsa-agent-step-ended')).toBeVisible({ timeout: 30_000 });
    expect(await axeViolations(page), theme).toEqual([]);
  }
  await page.context().close();
});
