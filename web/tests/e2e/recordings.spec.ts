import { randomBytes } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { PROMPT, appUrl, hookOf, openAppShell, openTarget, playerHook, screenText, typeLine } from './app-helpers.ts';
import { recordingState } from './app-recordings-helpers.ts';
import { authUrl } from './helpers.ts';

// Recordings: every terminal session is recorded; the page lists the recordings and
// plays them, and a `fail_closed` session's input pauses while its recording is behind. The first
// `--dev` server (SALSA_URL) records with the defaults; the second (SALSA_AUTH_URL) is
// `fail_closed` with `freeze_after_s = 5`.
//
// In the app: the list is Recordings (`/app/recordings`), its item a row
// of the table, and `?play=ID` is the recording's page (`/app/recordings/ID`), its player
// `<salsa-player>` read through the app's hook (`playerHook`: the old page's `playerText()` and
// `playerPosition()`). The player's words are the app's (Ready, Paused, Ended). A tampered
// recording fails the recording's verification, which the page shows before any player; the
// paused input is the session bar's notice, and the old status bar's policy notice the session's
// `recording` notice (the hook's `notices()`), from which the old bar's words came.

function playerText(page: Page): Promise<string> {
  return playerHook(page).playerText();
}

/** A marker the command line doesn't hold: `printf` prints MARK-SUFFIX, its command line doesn't. */
function marker(): { command: string; text: string } {
  const suffix = randomBytes(4).toString('hex');
  return { command: `printf '%s-%s\\n' MARK ${suffix}`, text: `MARK-${suffix}` };
}

/** The session's id, from the hook. */
async function sessionId(page: Page): Promise<string> {
  const id = (await hookOf(page).state())?.session ?? '';
  expect(id).toMatch(/^s-[0-9a-f]{24}$/);
  return id;
}

/** The row of recording `id` in Recordings. */
function recordingRow(page: Page, id: string) {
  return page.locator('tr', { has: page.getByTestId(`salsa-recording-${id}`) });
}

/** Opens dev-ssh, prints a marker, exits, and waits for the recording to be complete. Returns the
 * session's id and the marker. */
async function recordSession(page: Page): Promise<{ id: string; text: string }> {
  await openAppShell(page);
  const id = await sessionId(page);
  const { command, text } = marker();
  await typeLine(page, command);
  await expect.poll(() => screenText(page)).toMatch(new RegExp(`^${text}$`, 'm'));
  await typeLine(page, 'exit');
  await expect(page.getByTestId('app-session-status')).toHaveText('Closed');
  await recordingState(page, id, 'complete');
  return { id, text };
}

test('a closed session is listed and plays back', async ({ page }) => {
  const { id, text } = await recordSession(page);
  await page.goto(appUrl('recordings'));
  const row = recordingRow(page, id);
  // Its target, who, kind, length and state.
  await expect(row.locator('td')).toHaveText(['dev-ssh', 'dev', 'Terminal', /^\d+:\d\d$/, 'Complete']);

  await page.getByTestId(`salsa-recording-${id}`).click();
  await expect(page).toHaveURL(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(/^dev-ssh · /);
  await expect(page.getByTestId('app-recording-details')).toContainText('dev-ssh');
  // Only the player and the user's menu: no targets, no list.
  await expect(page.getByTestId('app-user-menu')).toBeVisible();
  await expect(page.getByTestId('app-home')).toHaveCount(0);
  await expect(page.getByTestId('salsa-recordings-table')).toHaveCount(0);
  await expect(page.getByTestId('app-player-error')).toHaveCount(0);
  expect((await playerText(page)).trim()).toBe('');

  await page.getByTestId('app-player-speed').selectOption('16');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 20_000 });
  expect(await playerText(page)).toMatch(new RegExp(`^${text}$`, 'm'));
  await expect(page.getByTestId('app-player-toggle')).toHaveAccessibleName('Play');

  // Download saves ID.cast, the contract's recording_cast, which starts with a version 2 header.
  const cast = page.waitForResponse((r) => new URL(r.url()).pathname === `/api/v1/recordings/${id}/cast`);
  const saved = page.waitForEvent('download');
  await page.getByTestId('app-player-download').click();
  expect((await cast).status()).toBe(200);
  const download = await saved;
  expect(download.suggestedFilename()).toBe(`${id}.cast`);
  const first = JSON.parse(readFileSync(await download.path(), 'utf8').split('\n')[0]!) as { version: number; title: string };
  expect(first.version).toBe(2);
  expect(first.title).toBe(`dev-ssh · ${id}`);
});

test('seeking shows the screen at that moment', async ({ page }) => {
  const { id, text } = await recordSession(page);
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const seek = page.getByTestId('app-player-seek');
  const end = (await seek.getAttribute('max')) ?? '0';
  expect(Number(end)).toBeGreaterThan(0);

  // The end, while paused: the final screen.
  await seek.fill(end);
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
  await expect.poll(() => playerText(page)).toMatch(new RegExp(`^${text}$`, 'm'));
  expect(await playerText(page)).toContain('exit');
  // The slider ends at the recording's whole length, the one its details say, rounded up: the
  // player is at its own end there, its last event's time, and the slider shows the end.
  const played = await page.getByTestId('app-player-element').evaluate((e) => (e as unknown as { duration: number }).duration);
  const { duration_ms } = (await (await page.request.get(new URL(`/api/v1/recordings/${id}`, page.url()).href)).json()) as { duration_ms: number };
  expect(Number(end)).toBe(Math.ceil(Math.max(played, duration_ms)));
  expect(await playerHook(page).playerPosition()).toBe(played);
  await expect(seek).toHaveValue(end);

  // 0: an empty screen.
  await seek.fill('0');
  await expect.poll(async () => (await playerText(page)).trim()).toBe('');
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
  await expect(page.getByTestId('app-player-time')).toHaveText(/^0:00 \/ \d+:\d\d$/);
});

test('a live session is listed as live', async ({ page, context }) => {
  await openAppShell(page);
  const id = await sessionId(page);
  const other = await context.newPage();
  await other.goto(appUrl('recordings'));
  const row = recordingRow(other, id);
  await expect(row.locator('td').last()).toHaveText('Live');
  await expect(other.getByTestId(`salsa-recording-${id}`)).toHaveAttribute('href', `/app/recordings/${id}`);
  await other.close();
});

test("a tampered recording shows an error and doesn't play", async ({ page }) => {
  const { id } = await recordSession(page);
  const state = process.env['SALSA_E2E_STATE'];
  if (!state) throw new Error('SALSA_E2E_STATE is unset: global-setup.ts starts the server');
  // A byte of the first segment's seal: past the header (its JSON's length is at bytes 10–13),
  // the segment's 4-byte length and its 61 bytes of fields.
  const file = path.join(state, 'spool', `${id}.rec`);
  const bytes = readFileSync(file);
  const first = 14 + bytes.readUInt32BE(10);
  bytes[first + 4 + 61 + 2]! ^= 0x01;
  writeFileSync(file, bytes);

  await page.goto(appUrl(`recordings/${id}`));
  const error = page.getByTestId('app-recording-verification');
  await expect(error).toHaveAttribute('data-ok', 'false');
  await expect(error).toBeVisible();
  await expect(error).toHaveAttribute('role', 'alert');
  await expect(error).toContainText('failed its integrity check (segment 0:');
  // No player, so nothing to play and nothing shown.
  await expect(page.getByTestId('app-player-toggle')).toHaveCount(0);
  await expect(page.locator('salsa-player')).toHaveCount(0);
});

test('input pauses while the recording is behind, and the page says so', async ({ page }) => {
  await openTarget(page, 'pw-vault', '', authUrl());
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  const id = await sessionId(page);
  const stall = async (stalled: boolean) => {
    const response = await page.request.post(`${authUrl()}/api/dev/sessions/${id}/spool`, { data: { stall: stalled } });
    expect(response.status()).toBe(200);
  };
  const paused = page.getByTestId('app-session-recording');
  await expect(paused).toBeHidden();
  const blocked = async () => (await hookOf(page).notices()).filter((n) => n.kind === 'recording' && n.action === 'blocked').length;
  expect(await blocked()).toBe(0);

  // The spool stalls, and output goes on: the recording falls behind, and input pauses.
  await stall(true);
  await typeLine(page, 'echo STALLED-$((6*7))');
  await expect.poll(() => screenText(page)).toMatch(/^STALLED-42$/m);
  await expect(paused).toBeVisible({ timeout: 8000 });
  await expect(paused).toHaveText("Input is paused: this session’s recording is behind. What you type is ignored until it catches up.");
  await expect(paused).toHaveAttribute('role', 'status');
  await expect.poll(blocked).toBeGreaterThan(0);
  // Typed now, it never runs, not even after the resume.
  await typeLine(page, 'echo NEVER-$((1+1))');
  await page.waitForTimeout(700);

  await stall(false);
  await expect(paused).toBeHidden({ timeout: 3000 });
  await typeLine(page, 'echo AFTER-$((2+3))');
  await expect.poll(() => screenText(page)).toMatch(/^AFTER-5$/m);
  expect(await screenText(page)).not.toContain('NEVER-2');
  expect(await screenText(page)).not.toContain('NEVER');
});
