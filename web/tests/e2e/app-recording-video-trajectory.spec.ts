// What the agent did, beside a desktop recording's video,
// on the `--dev` server: the dev agent opens a desktop tagged prod over MCP, observes it, makes a
// click the policy holds, which the dev user confirms, and makes it again. The recording's Video tab
// lists the calls and the approval in order, each a seek; each opens to its body (the arguments,
// the result, the observation's screen; the approval's screen); the one the video has reached is
// marked, and the click is drawn over the video where it landed, for a while after it.

import { expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { heldOf, pageApi } from './app-inbox-helpers.ts';
import { agentRecording, recordingState } from './app-recordings-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktop: Desktop | undefined;
let handle: string | undefined;
test.afterEach(async ({ page }) => {
  if (handle !== undefined) await devMcp(page, 'session_close', { handle }).catch(() => {});
  await desktop?.done();
  desktop = undefined;
  handle = undefined;
});

const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

test("a desktop recording's Video tab lists the agent's calls and approvals, each a seek with its body, and marks its clicks @app", async ({ page }) => {
  test.setTimeout(120_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const opened = await devMcp(page, 'session_open', { target: desktop.target, open_key: `trajectory-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  const id = agentRecording(handle);
  const observed = await devMcp(page, 'observe', { handle });
  expect(observed.isError, JSON.stringify(observed.sc)).toBe(false);
  const image = observed.sc['image'] as { width: number; height: number };
  // The click, in the image's space: held, confirmed by the dev user, made again.
  const act = { handle, return: 'none', actions: [{ type: 'click', x: 200, y: 100 }] };
  const held = heldOf(await devMcp(page, 'act', act));
  expect((await pageApi(page, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' })).status).toBe(200);
  const ran = await devMcp(page, 'act', act);
  expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);
  // Past the marks' while: the end of the video shows none.
  await page.waitForTimeout(2500);
  expect((await devMcp(page, 'session_close', { handle })).isError).toBe(false);
  handle = undefined;
  await recordingState(page, id, 'complete');

  // The page's Video tab: the calls and the approval's changes, in the recording's order.
  await page.goto(appUrl(`recordings/${id}`));
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });
  const entries = page.getByTestId('app-trajectory-entry');
  const seeks = page.getByTestId('app-trajectory-seek');
  await expect(page.getByTestId('app-trajectory')).toHaveAccessibleName('What the agent did');
  const rows = await seeks.allTextContents();
  const at = (pattern: RegExp) => {
    const k = rows.findIndex((r) => pattern.test(r));
    expect(k, `${pattern} in ${JSON.stringify(rows)}`).toBeGreaterThanOrEqual(0);
    return k;
  };
  const open = at(/^0:\d\d · Opened the session #1 session_open$/);
  const observe = at(/^0:\d\d · Looked at the screen #2 observe$/);
  // The held act answered approval_required: it waited for a person, and didn't fail.
  const refused = at(/^0:\d\d · Used the mouse or keyboard · held for a person to confirm #3 act$/);
  const approval = at(new RegExp(`^0:\\d\\d · Asked a person to confirm ${held.id} · pending$`));
  const acted = at(/^0:\d\d · Used the mouse or keyboard #4 act$/);
  expect(open < observe && observe < refused && refused < approval && approval < acted).toBe(true);
  const times = await entries.evaluateAll((els) => els.map((e) => Number(e.getAttribute('data-t-ms'))));
  expect([...times].sort((a, b) => a - b)).toEqual(times);

  // The observation's body: its arguments, its result, and the screen it saw, loaded.
  const observeEntry = entries.nth(observe);
  await expect(observeEntry.locator('summary')).toHaveText('What call #2 sent and got');
  await observeEntry.locator('summary').click();
  await expect(observeEntry.getByTestId('app-trajectory-arguments')).toContainText(`"handle": "${opened.sc['handle'] as string}"`);
  await expect(observeEntry.getByTestId('app-trajectory-result')).toContainText(`"width": ${image.width}`);
  const seen = observeEntry.getByTestId('app-trajectory-image').locator('img');
  await expect(seen).toHaveCount(1);
  await expect.poll(() => seen.evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBe(image.width);
  // The held act's: why it was refused.
  const refusedEntry = entries.nth(refused);
  await refusedEntry.locator('summary').click();
  await expect(refusedEntry.getByTestId('app-trajectory-error')).toContainText('"approval_required"');
  // The approval's: its action, and the screen it was held on.
  const approvalEntry = entries.nth(approval);
  await expect(approvalEntry.locator('summary')).toHaveText(`Confirmation ${held.id}`);
  await approvalEntry.locator('summary').click();
  await expect(approvalEntry.locator('dl')).toContainText('Call#3');
  const screen = approvalEntry.getByTestId('app-trajectory-image').locator('img');
  await expect(screen).toHaveAccessibleName(`The screen confirmation ${held.id} was held on`);
  await expect.poll(() => screen.evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);

  // A seek to the act that ran: the video pauses there, its row is current, and its click is drawn
  // where it landed in the picture, a press.
  const actMs = times[acted]!;
  await seeks.nth(acted).click();
  await expect.poll(() => page.getByTestId('app-video-element').evaluate((v) => Math.round((v as HTMLVideoElement).currentTime * 1000))).toBe(actMs);
  expect(await page.getByTestId('app-video-element').evaluate((v) => (v as HTMLVideoElement).paused)).toBe(true);
  await expect(entries.nth(acted)).toHaveAttribute('aria-current', 'true');
  await expect(page.locator('[data-testid="app-trajectory-entry"][aria-current="true"]')).toHaveCount(1);
  const mark = page.locator('[data-testid="app-video-mark"][data-call="4"]');
  await expect(mark).toHaveCount(1);
  await expect(mark).toHaveAttribute('data-press', 'true');
  const style = await mark.evaluate((m) => ({ left: (m as HTMLElement).style.left, top: (m as HTMLElement).style.top }));
  expect(Number.parseFloat(style.left)).toBeCloseTo((200 / image.width) * 100, 1);
  expect(Number.parseFloat(style.top)).toBeCloseTo((100 / image.height) * 100, 1);
  // The marks stand on the picture, inside the video's box.
  const box = (await page.getByTestId('app-video-element').boundingBox())!;
  const spot = (await mark.boundingBox())!;
  const [cx, cy] = [spot.x + spot.width / 2, spot.y + spot.height / 2];
  expect(cx).toBeGreaterThan(box.x);
  expect(cx).toBeLessThan(box.x + box.width);
  expect(cy).toBeGreaterThan(box.y);
  expect(cy).toBeLessThan(box.y + box.height);

  // A seek to the held act: it moved nothing, so nothing is drawn.
  await seeks.nth(refused).click();
  await expect(entries.nth(refused)).toHaveAttribute('aria-current', 'true');
  await expect(page.getByTestId('app-video-mark')).toHaveCount(0);

  // A seek back to the open: that row is current, and no mark is drawn.
  await seeks.nth(open).click();
  await expect(entries.nth(open)).toHaveAttribute('aria-current', 'true');
  await expect(page.getByTestId('app-video-mark')).toHaveCount(0);

  // The trajectory the page read is audited, as a playback of its own format.
  const audited = await page.request.get(`${salsaUrl()}/api/v1/audit?action=recording.played&subject=${id}&limit=200`, { headers: SAME_ORIGIN });
  expect(audited.status()).toBe(200);
  const items = ((await audited.json()) as { items: { detail: { format?: string } }[] }).items;
  expect(items.some((i) => i.detail.format === 'trajectory')).toBe(true);
});

test("a recording of no agent's session lists nothing beside its video, and a trajectory that can't be read says why @app", async ({ page }) => {
  test.setTimeout(90_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const opened = await devMcp(page, 'session_open', { target: desktop.target, open_key: `trajectory-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  const id = agentRecording(handle);
  expect((await devMcp(page, 'session_close', { handle })).isError).toBe(false);
  handle = undefined;
  await recordingState(page, id, 'complete');

  // A person's desktop session has no trajectory to list: one with no lines but its ends stands in.
  const trajectory = `**/api/v1/recordings/${id}/trajectory`;
  await page.route(trajectory, (route) =>
    route.fulfill({
      status: 200,
      contentType: 'application/jsonl',
      body: `${JSON.stringify({ trajectory: { recording: id } })}\n${JSON.stringify({ end: { calls: 0, approvals: 0, images: 0, partial_images: 0, state: 'complete' } })}\n`,
    }),
  );
  await page.goto(appUrl(`recordings/${id}`));
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });
  await expect(page.getByTestId('app-trajectory-state')).toHaveCount(0);
  await expect(page.getByTestId('app-trajectory')).toHaveCount(0);

  // A server that fails it: the reason, under a video that plays.
  await page.unroute(trajectory);
  await page.route(trajectory, (route) =>
    route.fulfill({
      status: 409,
      contentType: 'application/problem+json',
      body: JSON.stringify({ type: 'about:blank', title: 'Conflict', status: 409, detail: 'segment 3 changed', code: 'recording_invalid', retryable: false, errors: null }),
    }),
  );
  await page.reload();
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-trajectory-error-state')).toHaveText(/^The agent’s steps couldn’t be loaded: .+/);
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });

  // The real one, unrouted: the session's open and close.
  await page.unroute(trajectory);
  await page.reload();
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-trajectory-seek').first()).toHaveText(/^0:\d\d · Opened the session #1 session_open$/);
});
