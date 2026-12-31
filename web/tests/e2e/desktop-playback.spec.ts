import { type ChildProcess, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, playerHook } from './app-helpers.ts';
import {
  clickToPlay,
  clickXterm,
  closeRecorded,
  desktopPoint,
  desktopSnapshot,
  desktopStats,
  egressShown,
  openDesktop,
  patchesMatch,
  playerView,
  psnrAtLeast,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, patchesOn, playTone, rdpDesktopFor, rest, salsaCli, stopTone, typeKeys, xwdRgbSha256 } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

// Desktop recording playback: a desktop session recorded at the source, closed, and
// played in `/?play=ID&kind=desktop`. Each test has its own testenv and target, as the desktop
// specs do. `salsa-dev rec picture` (the gateway's model) is the oracle for every seek.
//
// In the app: the desktop opens at its deep link and closes with Close
// (desktop-app-helpers.ts); the list is Recordings, and the player the recording's page
// (`/app/recordings/ID`), its `<salsa-player>` read through the app's hook (`playerHook`: the old
// page's `desktopPlayer()`, and its desktop members read from the desktop session the player draws
// with). The player's words are the app's (Ready, Playing, Paused, Ended); its timeline is the
// recording's calls beside the player, each row's button a seek. A tampered recording fails the
// recording's verification, which the page shows before any player. The old page's
// `/api/recordings` went: the list is the contract's `recording_list`.

test.use({ viewport: { width: 1400, height: 1300 } });

/** The player's test id, for the hook and the desktop helpers' `which`. */
const PLAYER = 'app-player-element';
/** The browser's own requests: `--dev`'s browser is the dev principal. */
const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

let desktop: Desktop | undefined;
let patches: ChildProcess[] = [];
let tone: ChildProcess | undefined;

test.afterEach(async () => {
  stopTone(tone);
  tone = undefined;
  for (const p of patches) p.kill('SIGTERM');
  patches = [];
  await desktop?.done();
  desktop = undefined;
});

/** Opens the player for `id`, and waits for Ready. */
async function openPlayer(page: Page, id: string, base = salsaUrl()): Promise<void> {
  await page.goto(appUrl(`recordings/${id}`, base));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
}

/** `salsa-dev rec picture --at-ms T`: the oracle's picture. */
function recPicture(state: string, id: string, at: number): { frame_ms: number | null; sha256: string | null } {
  const r = spawnSync(
    env('SALSA_E2E_DEV_BIN'),
    ['rec', 'picture', '--state-dir', state, '--recording', id, '--at-ms', String(at)],
    { encoding: 'utf8' },
  );
  if (r.status !== 0) throw new Error(`rec picture: ${r.stderr}`);
  return JSON.parse(r.stdout) as { frame_ms: number | null; sha256: string | null };
}

/** Sets the seek bar to `ms`, as a drag does, and waits until the seek is over. */
async function seekTo(page: Page, ms: number): Promise<void> {
  await page.getByTestId('app-player-seek').evaluate((e: HTMLInputElement, value) => {
    e.value = String(value);
    e.dispatchEvent(new Event('input', { bubbles: true }));
  }, ms);
  await expect.poll(async () => (await playerView(page)).state, { timeout: 30_000 }).toMatch(/^(paused|ended)$/);
  expect((await playerView(page)).position_ms).toBe(ms);
}

/** The player's picture's RGB SHA-256, or null. */
async function rgbSha(page: Page): Promise<string | null> {
  const s = await playerHook(page).desktopSnapshot();
  return s === null ? null : s.rgbSha256;
}

/** The live session's picture's RGB SHA-256, or null. */
async function liveSha(page: Page): Promise<string | null> {
  const s = await desktopSnapshot(page);
  return s === null ? null : s.rgbSha256;
}

/** The player's shown desktop canvas, in its shadow root. */
function playerCanvas(page: Page) {
  return page.getByTestId(PLAYER).locator('[data-testid=desktop-canvas]:not([hidden]), [data-testid=desktop-gl]:not([hidden])');
}

test("a vnc desktop's recording plays back to its last picture, and pauses while the page is hidden", async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  await openDesktop(page, desktop.target, 'rects');
  await clickXterm(page);
  await page.keyboard.type('echo played-back');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(1500);
  const id = await closeRecorded(page, state);
  const still = xwdRgbSha256(desktop.vnc);
  // Recordings' link to it.
  await page.goto(appUrl('recordings'));
  const link = page.getByTestId(`salsa-recording-${id}`);
  await expect(link).toHaveAttribute('href', `/app/recordings/${id}`, { timeout: 10_000 });
  await expect(page.locator('tr', { has: link }).locator('td').nth(2)).toHaveText('Desktop');
  await link.click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(new RegExp(`^${desktop.target} · `));
  await expect(page.getByTestId('app-recording-details')).toContainText(desktop.target);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  // A desktop: no Download (a cast's), no screen text, and its picture.
  await expect(page.getByTestId('app-player-download')).toHaveCount(0);
  expect(await playerHook(page).playerText()).toBe('');
  await expect(playerCanvas(page)).toBeVisible();
  // At 4x, a hidden page pauses it.
  await page.getByTestId('app-player-speed').selectOption('4');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Playing');
  await playerHook(page).setVisibility('hidden', {});
  await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
  // Shown again and played, it reaches the end, on the X screen as it was at the close.
  await playerHook(page).setVisibility(null, {});
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await expect.poll(() => playerHook(page).desktopSnapshot(), { timeout: 5000 }).toEqual(still);
});

test('seeking shows the picture the recording held at that moment', async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  await openDesktop(page, desktop.target, 'rects');
  await clickXterm(page);
  // Three screens, each a second or more after the last.
  for (const word of ['first', 'second', 'third']) {
    await page.keyboard.type(`echo ${word}-screen`);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(1200);
  }
  const id = await closeRecorded(page, state);
  await openPlayer(page, id);
  const d = (await playerView(page)).duration_ms;
  // Forward from 0, back, then forward past the second screen, and to the end.
  const times = [Math.round(d * 0.6), Math.round(d * 0.35), Math.round(d * 0.8), d];
  for (const t of times) {
    await seekTo(page, t);
    const want = recPicture(state, id, t);
    await expect.poll(() => rgbSha(page), { timeout: 5000 }).toBe(want.sha256);
  }
  // Only the backward seek asked again.
  expect((await playerView(page)).requests).toEqual([0, times[1]]);
});

test("an rdp passthrough recording plays back to the live session's last picture", async ({ page }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await rdpDesktopFor(state, ['--codec', 'progressive']);
  await openDesktop(page, desktop.target, 'passthrough');
  await egressShown(page, 'passthrough');
  await clickXterm(page);
  await typeKeys(page, 'echo progressive-played');
  await page.keyboard.press('Enter');
  // The live picture, still: the same in two snapshots half a second apart.
  let live: string | null = null;
  await expect
    .poll(
      async () => {
        const before = await liveSha(page);
        await page.waitForTimeout(500);
        live = await liveSha(page);
        return live !== null && live === before;
      },
      { timeout: 15_000 },
    )
    .toBe(true);
  const id = await closeRecorded(page, state);
  await openPlayer(page, id);
  await page.getByTestId('app-player-speed').selectOption('4');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 60_000 });
  await expect.poll(() => rgbSha(page), { timeout: 5000 }).toBe(live);
  expect(recPicture(state, id, (await playerView(page)).duration_ms).sha256).toBe(live);
  // desktopStats() reads the player's attachment.
  const stats = await playerHook(page).desktopStats();
  expect(stats.egress).toBe('passthrough');
  expect(stats.passthrough?.codecs['progressive'] ?? 0).toBeGreaterThan(0);
});

test('an H.264 recording plays back with its colours', async ({ page }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_VIDEO_STATE');
  const d = await rdpDesktopFor(state, ['--codec', 'avc420', '--gfx-reset'], { probe: ['--profile', 'video'] });
  desktop = d;
  await openDesktop(page, d.target, undefined, '', env('SALSA_VIDEO_URL'));
  await egressShown(page, 'passthrough');
  await patchesOn(d.vnc, patches);
  await expect
    .poll(async () => (await desktopStats(page)).passthrough?.codecs['avc420'] ?? 0, { timeout: 10_000 })
    .toBeGreaterThan(0);
  await psnrAtLeast(page, d.vnc, 33);
  const id = await closeRecorded(page, state);
  await openPlayer(page, id, env('SALSA_VIDEO_URL'));
  await page.getByTestId('app-player-speed').selectOption('2');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 60_000 });
  // The X screen is as it was at the close.
  await psnrAtLeast(page, d.vnc, 33, 10_000, PLAYER);
  await expect.poll(() => patchesMatch(page, d.vnc, PLAYER), { timeout: 10_000 }).toBe(true);
  // desktopStats() reads the player's attachment: its H.264 views.
  const stats = await playerHook(page).desktopStats();
  expect(stats.egress).toBe('passthrough');
  expect(stats.passthrough?.codecs['avc420'] ?? 0).toBeGreaterThan(0);
  expect(stats.passthrough?.h264.views ?? 0).toBeGreaterThan(0);
});

/** Each animation frame's clock and position, in the page, from now until `stopClock`. */
async function startClock(page: Page): Promise<void> {
  await page.evaluate((which) => {
    const w = window as unknown as { __clock?: [number, number][] | null };
    const clock: [number, number][] = [];
    w.__clock = clock;
    const hook = window.__salsaAppTest.of(which) as unknown as { desktopPlayer(): { position_ms: number } | null };
    const step = () => {
      if (w.__clock !== clock) return;
      const v = hook.desktopPlayer();
      if (v !== null) clock.push([performance.timeOrigin + performance.now(), v.position_ms]);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }, PLAYER);
}

/** What `startClock` sampled, which it stops: each [clock ms, position ms]. */
async function stopClock(page: Page): Promise<[number, number][]> {
  return page.evaluate(() => {
    const w = window as unknown as { __clock?: [number, number][] | null };
    const c = w.__clock ?? [];
    w.__clock = null;
    return c;
  });
}

/** The clock time the position reached `ms`, in `clock`. */
function reachedAt(clock: [number, number][], ms: number): number {
  for (let i = 1; i < clock.length; i++) {
    const [w0, p0] = clock[i - 1]!;
    const [w1, p1] = clock[i]!;
    if (p0 < ms && p1 >= ms) return w0 + ((ms - p0) / (p1 - p0)) * (w1 - w0);
  }
  throw new Error(`the position never passed ${ms} ms: ${JSON.stringify(clock.slice(0, 5))}…`);
}

/** Where `clock` stood still or went slower than `speed`: each [ms from its start, ms it lasted,
 * position ms] of a frame over 40 ms, or that moved the position under half of what it should. */
function stalls(clock: [number, number][], speed: number): number[][] {
  const out: number[][] = [];
  for (let i = 1; i < clock.length; i++) {
    const dw = clock[i]![0] - clock[i - 1]![0];
    const dp = clock[i]![1] - clock[i - 1]![1];
    if (dw > 40 || (dp >= 0 && dp < (dw * speed) / 2)) out.push([Math.round(clock[i]![0] - clock[0]![0]), Math.round(dw), Math.round(clock[i]![1])]);
  }
  return out;
}

test("a recording's sound plays at 1x to 8x in step with the picture, and not at 16x", async ({ page }) => {
  test.setTimeout(180_000);
  const state = env('SALSA_E2E_STATE');
  const d = await rdpDesktopFor(state, ['--audio']);
  desktop = d;
  await openDesktop(page, d.target);
  // The old page's gesture was the click on the target's button: in the app, a click into it.
  await clickToPlay(page);
  // Two seconds of quiet, a 10 s tone, and a second of quiet after it: at 8x, a quarter of a second
  // of quiet before the tone's onset and 1.25 s of tone, for the worklet's 500 ms measure.
  await page.waitForTimeout(2000);
  tone = playTone(d.vnc, ['--hz', '1000', '--ms', '10000']);
  await new Promise((resolve) => tone!.once('exit', resolve));
  await page.waitForTimeout(1000);
  const id = await closeRecorded(page, state);
  // The sound is recorded: the adapter sends a frame every 20 ms while the session is open.
  const lines = salsaCli(['recording', 'export', id, '--format', 'jsonl'], state);
  expect(lines.status).toBe(0);
  const sound = lines.stdout
    .split('\n')
    .filter(Boolean)
    .map((l) => JSON.parse(l) as { kind?: string })
    .filter((r) => r.kind === 'audio');
  expect(sound.length).toBeGreaterThanOrEqual(500);
  // Where the tone starts in the recording: its one onset, its audio records decoded with libopus.
  const oracle = spawnSync(env('SALSA_E2E_DEV_BIN'), ['rec', 'sound', '--state-dir', state, '--recording', id], { encoding: 'utf8' });
  expect(oracle.status, oracle.stderr).toBe(0);
  const onsetsMs = (JSON.parse(oracle.stdout) as { onsets_ms: number[] }).onsets_ms;
  expect(onsetsMs).toHaveLength(1);
  const toneAt = onsetsMs[0]!;
  expect(toneAt).toBeGreaterThan(1500);
  await openPlayer(page, id);
  const audio = () => playerHook(page).desktopAudio();

  /** Played from the start at `speed`: the sound's onset is heard within 250 ms of the position
   * (the picture) reaching the tone, at its pitch, and it plays on. */
  async function inStep(speed: number): Promise<void> {
    if ((await playerView(page)).position_ms > 0) await seekTo(page, 0);
    await page.getByTestId('app-player-speed').selectOption(String(speed));
    await expect(page.getByTestId('app-player-sound')).toHaveCount(0);
    const onsets = (await audio()).onsets.length;
    await startClock(page);
    await page.getByTestId('app-player-toggle').click();
    await expect(page.getByTestId('app-player-state')).toHaveText('Playing');
    await expect.poll(async () => (await audio()).onsets.length, { timeout: 20_000, intervals: [50] }).toBeGreaterThan(onsets);
    const heard = (await audio()).onsets[onsets]!;
    expect((await playerView(page)).audio.state).toBe('playing');
    const under = (await audio()).underruns;
    try {
      // During the tone (1.25 s at 8x), read as often as the worklet says (each 250 ms): its pitch
      // over the last 500 ms.
      await expect.poll(async () => Math.abs((await audio()).freq_hz - 1000), { timeout: 20_000, intervals: [50] }).toBeLessThanOrEqual(20);
      if (speed === 1) {
        const played = (await audio()).played_ms;
        await expect.poll(async () => (await audio()).played_ms, { timeout: 5000 }).toBeGreaterThan(played);
        await page.getByTestId('app-player-toggle').click();
        await expect(page.getByTestId('app-player-state')).toHaveText('Paused');
      } else {
        await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
      }
    } catch (e) {
      const clock = await stopClock(page);
      const a = await audio();
      throw new Error(
        `at ${speed}x: ${String(e)}\nunderruns since the onset: ${a.underruns - under}; the position's stalls [ms, lasted, at]: ${JSON.stringify(stalls(clock, speed).slice(0, 30))}`,
      );
    }
    const clock = await stopClock(page);
    const lag = heard - reachedAt(clock, toneAt);
    const said = `${speed}x: heard ${Math.round(lag)} ms after shown; stalls ${JSON.stringify(stalls(clock, speed).slice(0, 10))}`;
    test.info().annotations.push({ type: 'lag', description: said });
    console.log(`sound ${said}`);
    expect(Math.abs(lag), `at ${speed}x the tone was heard ${Math.round(lag)} ms after it was shown`).toBeLessThanOrEqual(250);
  }

  for (const speed of [1, 2, 4, 8]) await inStep(speed);

  // At 16x the player says it is too fast for sound, and nothing plays while the position passes
  // the tone.
  await seekTo(page, 0);
  await page.getByTestId('app-player-speed').selectOption('16');
  await expect(page.getByTestId('app-player-sound')).toHaveText('No sound at 16× (sound plays up to 8×)');
  expect((await playerView(page)).audio.state).toBe('fast');
  await page.waitForTimeout(600);
  const before = (await audio()).played_ms;
  const frames = (await playerView(page)).audio.frames;
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await page.waitForTimeout(600);
  expect((await audio()).played_ms).toBe(before);
  const v = await playerView(page);
  expect(v.audio.frames).toBe(frames);
  expect(v.audio.state).toBe('fast');
  // Back at 8x, it says nothing.
  await page.getByTestId('app-player-speed').selectOption('8');
  await expect(page.getByTestId('app-player-sound')).toHaveCount(0);
  expect((await playerView(page)).audio.state).toBe('idle');

  // A seek ahead within the stream skips the sound with the picture: at 4x, paused inside the tone,
  // a seek past its end into the quiet after it, and Play: nothing of the skipped tone is heard.
  await page.getByTestId('app-player-speed').selectOption('4');
  await seekTo(page, Math.round(toneAt + 8000));
  const quietAt = Math.round(toneAt + 10_400);
  expect((await playerView(page)).duration_ms).toBeGreaterThan(quietAt + 200);
  const requests = (await playerView(page)).requests.length;
  await seekTo(page, quietAt);
  // It went on with the stream (a reopened one has no queued records to skip).
  expect((await playerView(page)).requests).toHaveLength(requests);
  const onsets = (await audio()).onsets.length;
  const quietFrames = (await playerView(page)).audio.frames;
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  await page.waitForTimeout(600);
  // The quiet after the tone played (its frames went), and no onset with it.
  expect((await playerView(page)).audio.frames).toBeGreaterThan(quietFrames);
  expect((await audio()).onsets, 'the skipped tone was heard after the seek').toHaveLength(onsets);
});

test("a recording of a host's AAC keeps it, and plays it at 1x", async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const d = await rdpDesktopFor(state, ['--aac']);
  desktop = d;
  await openDesktop(page, d.target);
  await clickToPlay(page);
  await page.waitForTimeout(1000);
  tone = playTone(d.vnc, ['--hz', '1000', '--ms', '3000']);
  await new Promise((resolve) => tone!.once('exit', resolve));
  await page.waitForTimeout(1000);
  const id = await closeRecorded(page, state);
  // The recording holds the host's access units, one record each: 1,024 samples at 44.1 kHz.
  const lines = salsaCli(['recording', 'export', id, '--format', 'jsonl'], state);
  expect(lines.status).toBe(0);
  const sound = lines.stdout
    .split('\n')
    .filter(Boolean)
    .map((l) => JSON.parse(l) as { kind?: string })
    .filter((r) => r.kind === 'audio');
  expect(sound.length).toBeGreaterThanOrEqual(100);
  await openPlayer(page, id);
  const audio = () => playerHook(page).desktopAudio();
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Playing');
  await expect.poll(async () => Math.abs((await audio()).freq_hz - 1000), { timeout: 20_000 }).toBeLessThanOrEqual(20);
  expect((await playerView(page)).audio.state).toBe('playing');
});

test("an agent's desktop recording lists its calls, and a click seeks to one", async ({ page }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  const opened = await rest(page, 'POST', '/sessions', { target: desktop.target, open_key: `play-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  const observed = await rest(page, 'POST', `/sessions/${handle}/observe`, {});
  expect(observed.status).toBe(200);
  await page.waitForTimeout(500);
  const acted = await rest(page, 'POST', `/sessions/${handle}/act`, {
    space: 'screen',
    return: 'none',
    actions: [{ type: 'click', x: 200, y: 100 }],
  });
  expect(acted.status).toBe(200);
  await page.waitForTimeout(1000);
  const closed = await rest(page, 'DELETE', `/sessions/${handle}`);
  expect(closed.status).toBe(204);
  // Its recording: the one desktop recording of this test's target (the contract's recording_list).
  const target = desktop.target;
  let id = '';
  await expect
    .poll(
      async () => {
        const url = `${salsaUrl()}/api/v1/recordings?kind=desktop&target=${encodeURIComponent(target)}`;
        const list = (await (await page.request.get(url, { headers: SAME_ORIGIN })).json()) as {
          items: { id: string; kind: string; target: string; state: string }[];
        };
        const r = list.items.find((x) => x.kind === 'desktop' && x.target === target);
        id = r?.id ?? '';
        return r?.state;
      },
      { timeout: 10_000 },
    )
    .toBe('complete');
  await openPlayer(page, id);
  const rows = page.getByTestId('app-recording-call');
  await expect(page.getByTestId('app-recording-calls')).toBeVisible();
  await expect(rows).toHaveCount(4);
  const statuses = [opened.status, observed.status, acted.status, closed.status];
  const tools = ['session_open', 'observe', 'act', 'session_close'];
  const words = ['Opened the session', 'Looked at the screen', 'Used the mouse or keyboard', 'Closed the session'];
  for (let i = 0; i < 4; i++) {
    await expect(rows.nth(i)).toHaveAttribute('data-kind', 'call');
    await expect(rows.nth(i)).toHaveText(new RegExp(`^\\d+:\\d\\d · ${words[i]} #${i + 1} ${tools[i]} · ${statuses[i]}$`));
  }
  expect((await playerView(page)).timeline).toBe(4);
  // A click on the act's row seeks to it, paused.
  const act = rows.nth(2);
  const at = Number(await act.getAttribute('data-t-ms'));
  await act.getByRole('button').click();
  await expect.poll(async () => (await playerView(page)).state, { timeout: 30_000 }).toBe('paused');
  expect(Math.abs((await playerView(page)).position_ms - at)).toBeLessThanOrEqual(1);
  await expect(act).toHaveAttribute('aria-current', 'true');
  // At the end, the pointer is where the act clicked.
  await seekTo(page, (await playerView(page)).duration_ms);
  expect((await playerView(page)).pointer).toMatchObject({ x: 200, y: 100 });
});

test('the recorded pointer is drawn where it was', async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  await openDesktop(page, desktop.target, 'rects');
  const p = await desktopPoint(page, 300, 200);
  await page.mouse.move(p.x, p.y);
  await page.waitForTimeout(500);
  const cursor = (await desktopStats(page)).cursor as { width: number; height: number; hot_x: number; hot_y: number };
  expect(cursor).not.toBeNull();
  const id = await closeRecorded(page, state);
  await openPlayer(page, id);
  await seekTo(page, (await playerView(page)).duration_ms);
  const v = await playerView(page);
  expect(v.pointer).toEqual({ x: 300, y: 200, shape: [cursor.width, cursor.height], shown: true });
  // The hotspot of the drawn pointer, over that point of the scaled desktop.
  const canvas = (await playerCanvas(page).boundingBox())!;
  const pointer = page.getByTestId(PLAYER).locator('[part=pointer]');
  const drawn = (await pointer.boundingBox())!;
  const k = canvas.width / 1024;
  const hot = { x: drawn.x + cursor.hot_x * k, y: drawn.y + cursor.hot_y * k };
  expect(Math.abs(hot.x - (canvas.x + 300 * k))).toBeLessThanOrEqual(2);
  expect(Math.abs(hot.y - (canvas.y + 200 * k))).toBeLessThanOrEqual(2);
  // It takes no events.
  expect(await pointer.evaluate((e) => getComputedStyle(e).pointerEvents)).toBe('none');
});

test('a tampered desktop recording shows an error and draws nothing', async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  await openDesktop(page, desktop.target, 'rects');
  const id = await closeRecorded(page, state);
  // A byte of segment 0's seal, flipped.
  const file = path.join(state, 'spool', `${id}.rec`);
  const bytes = readFileSync(file);
  const first = 14 + bytes.readUInt32BE(10);
  bytes[first + 4 + 61 + 2]! ^= 1;
  writeFileSync(file, bytes);
  await page.goto(appUrl(`recordings/${id}`));
  const error = page.getByTestId('app-recording-verification');
  await expect(error).toHaveAttribute('data-ok', 'false', { timeout: 15_000 });
  await expect(error).toContainText('failed its integrity check (segment 0:');
  // No player: nothing to play, and nothing drawn.
  await expect(page.getByTestId('app-player-toggle')).toHaveCount(0);
  await expect(page.locator('salsa-player')).toHaveCount(0);
});

/** The RGBA of `canvas` (a canvas in the player's shadow root), its size, and its `data-t-ms`. */
async function canvasPixels(page: Page, testid: string): Promise<{ width: number; height: number; data: number[]; tMs: string | undefined }> {
  return page.getByTestId(PLAYER).locator(`[data-testid=${testid}]`).evaluate((c: HTMLCanvasElement) => {
    const d = c.getContext('2d')!.getImageData(0, 0, c.width, c.height);
    return { width: c.width, height: c.height, data: Array.from(d.data), tMs: c.dataset['tMs'] };
  });
}

/** The share of pixels whose RGB differ between an RGBA picture and an RGB one of its size. */
function differing(rgba: { data: number[] }, rgb: Buffer): number {
  let n = 0;
  const pixels = rgba.data.length / 4;
  for (let i = 0; i < pixels; i++) {
    if (rgba.data[i * 4] !== rgb[i * 3] || rgba.data[i * 4 + 1] !== rgb[i * 3 + 1] || rgba.data[i * 4 + 2] !== rgb[i * 3 + 2]) n += 1;
  }
  return n / pixels;
}

test("a seek shows the display checkpoint before its target at once, and the seek bar's thumbnail shows it", async ({ page }) => {
  // Two screens held 6.5 s each, then four seeks: past the suite's 30 s.
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  await openDesktop(page, desktop.target, 'rects');
  await clickXterm(page);
  // Two screens, each held past a checkpoint's 5 s.
  for (const word of ['first', 'second']) {
    await page.keyboard.type(`echo ${word}-checkpoint`);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(6500);
  }
  const id = await closeRecorded(page, state);
  await openPlayer(page, id);
  const d = (await playerView(page)).duration_ms;
  // To the end: the checkpoint before it is asked for at once.
  await seekTo(page, d);
  let v = await playerView(page);
  expect(v.checkpoints.requests).toEqual([d]);
  // A second back: the records are asked for again, and meanwhile the checkpoint before it shows
  // over the desktop; once the exact picture is drawn, it is hidden.
  await seekTo(page, d - 1000);
  v = await playerView(page);
  expect(v.requests).toEqual([0, d - 1000]);
  expect(v.checkpoints.requests[0]).toBe(d);
  expect(v.checkpoints.shown).toBeGreaterThanOrEqual(1);
  expect(v.checkpoints.showing).toBeNull();
  const overlay = page.getByTestId(PLAYER).locator('[data-testid=player-checkpoint]');
  await expect(overlay).toBeHidden();
  const shot = await canvasPixels(page, 'player-checkpoint');
  const tMs = Number(shot.tMs);
  expect(tMs).toBeGreaterThan(0);
  expect(tMs).toBeLessThanOrEqual(d - 1000);
  expect([shot.width, shot.height]).toEqual([1024, 768]);
  // It is the picture the records draw at its time (a blinking cursor's few pixels aside).
  await seekTo(page, tMs);
  const exact = await playerHook(page).desktopRgb();
  expect([exact?.width, exact?.height]).toEqual([1024, 768]);
  expect(differing(shot, Buffer.from(exact!.rgb, 'base64'))).toBeLessThan(0.002);
  // A seek before it asks for the one before.
  await seekTo(page, tMs - 1);
  v = await playerView(page);
  expect(v.checkpoints.requests.at(-1)).toBe(tMs - 1);

  // The seek bar's thumbnail: the time under the pointer, and its checkpoint.
  const bar = page.getByTestId('app-player-seek');
  const box = (await bar.boundingBox())!;
  await page.mouse.move(box.x + box.width - 1, box.y + box.height / 2);
  const thumb = page.getByTestId('app-player-thumb');
  await expect(thumb).toBeVisible();
  const picture = page.getByTestId('app-player-thumb-picture');
  await expect(picture).toBeVisible();
  await expect(picture).toHaveAttribute('data-t-ms', /^\d+$/);
  const shown = Number(await picture.getAttribute('data-t-ms'));
  expect(shown).toBeLessThanOrEqual(d);
  const at = Math.round(((box.width - 1) / box.width) * d);
  const s = Math.floor(at / 1000);
  await expect(page.getByTestId('app-player-thumb-time')).toHaveText(`${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`);
  // Before the first checkpoint: the time alone.
  await page.mouse.move(box.x + 1, box.y + box.height / 2);
  await expect(page.getByTestId('app-player-thumb-time')).toHaveText('0:00');
  await expect(picture).toBeHidden();
  // Away from the bar: gone.
  await page.mouse.move(box.x + box.width / 2, box.y - 200);
  await expect(thumb).toBeHidden();
});
