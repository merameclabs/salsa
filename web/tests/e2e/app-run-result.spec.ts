// What came of a finished run, for the person who judges it, on the --dev server with the fake
// provider: its row in Runs has the agent's words to their end, and its page starts with what was asked,
// what the agent says it did, and each thing it sent, with what it typed and the screen after it, at a
// size to read on a phone; on a host, each command that may have changed something, with its output.
// The screens are those the agent was sent: a typed secret that Salsa covered for it is covered here.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, playerHook, themed, withTheme, withoutTestId } from './app-helpers.ts';
import { heldOf, pageApi } from './app-inbox-helpers.ts';
import { agentRecording, recordingState } from './app-recordings-helpers.ts';
import { type Step, type Vendor, devMcp, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, pngRgb, salsaCli, sshTargetFor, xtermCell } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

const PHONE = { width: 390, height: 844 };
let desk: Desktop | null = null;
let host: SshTarget | null = null;
let vendor: Vendor | null = null;
let secret: string | null = null;
const provider = providerName();
test.afterEach(async ({ page }) => {
  if (desk !== null) await stopRunsOn(page, new Set([desk.target]));
  if (secret !== null) salsaCli(['secret', 'remove', secret], env('SALSA_E2E_STATE'));
  await removeProvider(page, provider);
  vendor?.stop();
  await desk?.done();
  host?.done();
  desk = null;
  host = null;
  vendor = null;
  secret = null;
});

/** Runs `steps` on `target` to its end (`how` its row says it), and opens Runs with it alone: the run's id. */
async function finished(page: Page, target: string, task: string, steps: Step[], how = 'Done'): Promise<string> {
  vendor = await startVendor(steps);
  await setUpProvider(page, provider, vendor);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider, task } });
  expect(r.status(), await r.text()).toBe(201);
  const { id } = (await r.json()) as { id: string };
  await onlyRunsOn(page, new Set([target]), new Set([provider]));
  await page.goto(appUrl('runs'));
  await expect(page.locator(`[data-run="${id}"]`).getByTestId('app-runs-run-pill')).toHaveText(how, { timeout: 30_000 });
  return id;
}

const SAID =
  'I booked the train on the form: from Berlin, to Frankfurt, on 13 January 2027, leaving at 09:00. The page confirmed the booking and gave seat 42 in the first carriage. ' +
  'I typed only the name of the town, as you wrote it, and the form offered no choice between towns of that name. Please check: it booked Frankfurt (Oder), not Frankfurt am Main.';

test('a finished run shows what was asked, all its agent said, and each thing it sent with the screen after it @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const page = await themed(browser, 'light');
  await page.setViewportSize(PHONE);
  desk = await desktopFor(env('SALSA_E2E_STATE'));
  const id = await finished(page, desk.target, 'Book me a train to the book fair', ['click', 300, 200, 'type', 'echo Frankfurt', 'say', 'Now I send it.', 'key', 'Return', 'say', SAID, 'done']);
  const row = page.locator(`[data-run="${id}"]`);

  // Its row: the agent's last sentence, which says what is wrong, isn't cut off.
  const words = row.getByTestId('app-runs-run-summary');
  await expect(words).toHaveText(SAID);
  expect(await words.evaluate((e) => e.scrollHeight <= e.clientHeight)).toBe(true);

  await row.getByTestId('app-runs-run-open').click();
  const result = page.getByTestId('app-run-result');
  await expect(result).toContainText('Book me a train to the book fair');
  await expect(page.getByTestId('app-run-result-how')).toHaveText('It said:');
  await expect(page.getByTestId('app-run-result-said')).toHaveText(SAID);
  await expect(page.getByTestId('app-run-result-said')).toBeInViewport({ ratio: 1 });
  // One thing sent, though two acts made it: what was typed, and the screen after Return.
  const change = page.getByTestId('app-run-result-change');
  await expect(change).toHaveCount(1);
  await expect(change).toContainText('Typed echo Frankfurt');
  const image = change.locator('img');
  await expect.poll(() => image.evaluate((e: HTMLImageElement) => e.naturalWidth)).toBeGreaterThan(600);
  // Its text can be read on a phone, and the page itself doesn't scroll sideways. It is a look at
  // the screen, in a box much smaller than it (the player has the screen whole), under the player.
  expect(await image.evaluate((e: HTMLImageElement) => e.getBoundingClientRect().width / e.naturalWidth)).toBeCloseTo(0.6, 2);
  const look = (await change.getByTestId('app-run-result-screen').boundingBox())!;
  expect(look.height).toBeLessThanOrEqual(180);
  expect(look.height).toBeLessThan((await image.boundingBox())!.height);
  expect(look.y).toBeGreaterThan((await page.locator('.recording-played').boundingBox())!.y);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
  // What was asked and said: before the steps and the player; for an address that names a moment, after them.
  const played = page.locator('.recording-played');
  expect((await result.boundingBox())!.y).toBeLessThan((await played.boundingBox())!.y);
  const moment = await page.getByTestId('salsa-agent-moment').first().getAttribute('href');
  await page.goto(new URL(moment!, salsaUrl()).href);
  await expect(result).toBeVisible({ timeout: 30_000 });
  expect((await result.boundingBox())!.y).toBeGreaterThan((await played.boundingBox())!.y);

  for (const theme of ['light', 'dark'] as const) {
    await withTheme(page, theme);
    await page.reload();
    await expect(change).toBeVisible({ timeout: 30_000 });
    expect(await axeViolations(page), theme).toEqual([]);
    expect(await withoutTestId(page), 'controls with no test id').toEqual([]);
  }
  await page.context().close();
});

test('a finished run on a host shows its commands that may have changed something, with their output @app', async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize(PHONE);
  const id = await finished(page, 'dev-ssh', 'Count the logins', ['shell', 'hostname', 'shell', 'true; touch /dev/null && echo three of 300 left out', 'say', 'All done.', 'done']);
  await page.locator(`[data-run="${id}"]`).getByTestId('app-runs-run-open').click();
  const change = page.getByTestId('app-run-result-change');
  await expect(change).toHaveCount(1);
  await expect(change).toContainText('run true; touch /dev/null');
  await expect(change.locator('pre')).toContainText('three of 300 left out');
  // The recording's terminal, once drawn under it, leaves the page at its top.
  await expect(page.getByTestId('app-player-toggle')).toBeEnabled({ timeout: 30_000 });
  expect(await page.evaluate(() => scrollY)).toBe(0);
});

test('a command that waited for its person to confirm plays as what happened, not as a failure @app', async ({ page }) => {
  test.setTimeout(120_000);
  // A host tagged prod: the built-in policy holds its commands for a person's yes.
  host = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'prod'], 'held-ran');
  vendor = await startVendor(['shell', 'echo held-then-ran', 'say', 'Printed.', 'done']);
  await setUpProvider(page, provider, vendor);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target: host.target, provider, task: 'Print a line' } });
  expect(r.status(), await r.text()).toBe(201);
  const { id } = (await r.json()) as { id: string };
  await onlyRunsOn(page, new Set([host.target]), new Set([provider]));
  await page.goto(appUrl('runs'));
  const row = page.locator(`[data-run="${id}"]`);
  await row.getByTestId('app-runs-run-confirm').click({ timeout: 30_000 });
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Done', { timeout: 60_000 });
  await row.getByTestId('app-runs-run-open').click();
  // Its recording opens with its last screen as its picture, the time at its start, of its whole length.
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused', { timeout: 30_000 });
  await expect.poll(() => playerHook(page).playerText()).toMatch(/^Confirmed\.$/m);
  await expect(page.getByTestId('app-player-time')).toHaveText(/^0:00 \/ \d+:\d\d$/);
  await page.getByTestId('app-player-speed').selectOption('16');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 60_000 });
  // The held command: that it waited and was confirmed, under it; then it again, and what it printed.
  await expect
    .poll(() => playerHook(page).playerText())
    .toMatch(/^\$ echo held-then-ran +#\d+\nWaited for a person to confirm it\.\nConfirmed\.\n+\$ echo held-then-ran +#\d+\nheld-then-ran$/m);
  // Nothing of it reads as a failure, and none of the agent's waits, ids or timeouts is there.
  expect(await playerHook(page).playerText()).not.toMatch(/failed|approval|wait_event|timeout_ms|ap-[0-9a-f]/);
});

test('a run that failed says why it ended, and lays the words on no agent @app', async ({ page }) => {
  test.setTimeout(90_000);
  const refusal = JSON.stringify({ type: 'error', error: { type: 'invalid_request_error', message: 'You have reached your specified API usage limits.' } });
  const id = await finished(page, 'dev-ssh', 'Note the time', ['shell', 'touch /dev/null', 'answer', 400, refusal], 'Failed');
  await page.locator(`[data-run="${id}"]`).getByTestId('app-runs-run-open').click();
  await expect(page.getByTestId('app-run-result-how')).toContainText(`It failed: the model provider ${provider} refused it or couldn’t be reached.`);
  await expect(page.getByTestId('app-run-result-said')).toHaveText('the provider answered 400: You have reached your specified API usage limits.');
  await expect(page.getByTestId('app-run-result')).not.toContainText('It said:');
  await expect(page.getByTestId('app-run-result-change')).toHaveCount(1);
  // One that ended with no words says how it ended, and nothing under it.
  await page.route(`**/api/v1/runs/${id}/events*`, async (r) => {
    const got = await r.fetch();
    const body = (await got.json()) as { run: object };
    await r.fulfill({ response: got, json: { ...body, run: { ...body.run, state: 'stopped', ended_reason: null, summary: '' } } });
  });
  await page.reload();
  await expect(page.getByTestId('app-run-result-how')).toHaveText('Stopped.');
  await expect(page.getByTestId('app-run-result-said')).toHaveCount(0);
});

test('a secret covered on the screens the agent saw is covered on the ones its person is shown @app', async ({ page }) => {
  test.setTimeout(120_000);
  desk = await desktopFor(env('SALSA_E2E_STATE'));
  secret = `${desk.target}-otp`;
  expect(salsaCli(['secret', 'set', secret, '--target', desk.target, '--typeable'], desk.state, 'Otp4417aa90c2').status).toBe(0);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  // A model's run has no tool that types a vault secret; an agent's own session has: the page is
  // shown one of those, as a run's.
  const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `result-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  const recording = agentRecording(handle);
  expect((await devMcp(page, 'observe', { handle })).isError).toBe(false);
  const [c0, c1, r1] = [xtermCell(desk.vnc, 0, 0), xtermCell(desk.vnc, 1, 0), xtermCell(desk.vnc, 0, 1)];
  const [cw, ch] = [c1.x - c0.x, r1.y - c0.y];
  const region = { x: Math.round(c0.x - cw / 2), y: Math.round(c0.y - ch / 2), width: Math.round(40 * cw), height: Math.round(ch) };
  const act = { handle, space: 'screen', return: 'none', actions: [{ type: 'type_secret', ref: secret, region }] };
  const held = heldOf(await devMcp(page, 'act', act));
  expect((await pageApi(page, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' })).status).toBe(200);
  expect((await devMcp(page, 'act', act)).isError).toBe(false);
  // What was typed is sent by a click, whose screen still has it.
  const sent = await devMcp(page, 'act', { handle, space: 'screen', actions: [{ type: 'wait', ms: 1000 }, { type: 'click', x: Math.round(c0.x), y: Math.round(c0.y + 10 * ch) }] });
  expect(sent.isError, JSON.stringify(sent.sc)).toBe(false);
  expect((await devMcp(page, 'session_close', { handle })).isError).toBe(false);
  await recordingState(page, recording, 'complete');

  const at = new Date().toISOString();
  const run = { id: 'ru-0123456789abcdef01234567', task: 'Sign in', target: desk.target, kind: 'desktop', provider, model: 'm', targets: [desk.target], state: 'done', session: null, sessions: [{ target: desk.target, kind: 'desktop', handle, recording }],
    waiting: null, lapsed: null, wait: null, tokens: 1, budget: 100, skill: null, created_at: at, ended_at: at, since: null, step: null, answer: null, summary: 'Signed in.', ended_reason: null, failed_step: null };
  await page.route(`**/api/v1/runs/${run.id}/events*`, (r) => r.fulfill({ json: { run, events: [], after: 0 } }));
  await page.goto(appUrl(`recordings/${recording}?run=${run.id}`));
  const change = page.getByTestId('app-run-result-change');
  await expect(change).toHaveCount(1, { timeout: 30_000 });
  await expect(change).toContainText('Typed •••');
  const image = change.locator('img');
  await expect.poll(() => image.evaluate((e: HTMLImageElement) => e.naturalWidth)).toBeGreaterThan(0);
  // The picture's own pixels: grey over the echo, and the terminal as it was beside it.
  const png = await page.request.get(new URL((await image.getAttribute('src'))!, salsaUrl()).href, { headers: { 'Sec-Fetch-Site': 'same-origin' } });
  expect(png.status()).toBe(200);
  const { width, height, rgb } = pngRgb(await png.body());
  const [kx, ky] = [width / desk.vnc.width, height / desk.vnc.height];
  const seen = (x: number, y: number) => [...rgb.subarray(3 * (Math.round(y * ky) * width + Math.round(x * kx))).subarray(0, 3)];
  for (let cell = 2; cell < 15; cell += 1) {
    const px = seen(c0.x + cell * cw, c0.y);
    expect(px.every((v) => Math.abs(v - 0x40) <= 2), `cell ${cell}: ${px.join(',')}`).toBe(true);
  }
  expect(seen(c0.x + 5 * cw, c0.y + 3 * ch).every((v) => Math.abs(v - 0x40) <= 2)).toBe(false);
});
