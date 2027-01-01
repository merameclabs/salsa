import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { Kind, RecordsReader } from '../../packages/client/src/records.ts';
import { type PlayerTestHook, appUrl, withHook } from './app-helpers.ts';
import { closeRecorded, desktopStats, openDesktop, playerView, sessionId } from './desktop-app-helpers.ts';
import { type Desktop, env, rdpDesktopFor, summary, x11, xEnv } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

// Desktop playback's performance in Chromium (`measure play`). The test
// records the office load on a 1920 × 1080 Progressive testenv (typing at 6 characters a
// second, 10 wheel notches up and down every 5 s) for 10 s, closes the session, then, 5 times
// over: opens the player and times it from the page's load to `ready`; seeks to the end and times
// it (`ff_x`: recorded ms per wall ms); seeks back to the middle and times it; and plays 4 s at 1×,
// counting the presents against the recorded `FrameEnd`s it passed. Times are taken in the page,
// polling every 5 ms. With SALSA_PLAY_PERF_OUT set it writes its JSON object there
// (checks/41-desktop-recording-playback/play-perf.sh); without it, it runs a short version (3 s of load, one open) and checks
// that it ran.
//
// In the app: the desktop opens at its deep link with `?egress=passthrough`
// (the old page's open, which this test timed but didn't report, is home's link there), and the
// player is the recording's page (`/app/recordings/ID`), its `<salsa-player>` read through the
// app's hook (`playerHook`: the old page's `desktopPlayer()`). The records are the contract's
// `recording_records`.

const out = process.env['SALSA_PLAY_PERF_OUT'];
const OPENS = out ? 5 : 1;
const LOAD_MS = out ? 10_000 : 3000;
const PLAY_MS = 4000;

test.use({ viewport: { width: 2100, height: 1400 } });

/** The player's test id, for the hook. */
const PLAYER = 'app-player-element';
/** The browser's own requests: `--dev`'s browser is the dev principal. */
const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

let desktop: Desktop | undefined;
let children: ChildProcess[] = [];

test.afterEach(async () => {
  for (const c of children) c.kill('SIGTERM');
  children = [];
  await desktop?.done();
  desktop = undefined;
});

/** In the page: polls every 5 ms until the player's state matches `states`, and gives
 * `performance.now()` then (from the page's load). Before the app has drawn the player, it has no
 * view. */
async function untilState(page: Page, states: string[], timeoutMs = 120_000): Promise<number> {
  await withHook(page);
  return page.evaluate(
    ([states, timeoutMs, which]) =>
      new Promise<number>((resolve, reject) => {
        const start = performance.now();
        const view = () => {
          try {
            return (window.__salsaAppTest.of(which) as unknown as PlayerTestHook).desktopPlayer();
          } catch {
            return null;
          }
        };
        const poll = () => {
          const v = view();
          if (v !== null && states.includes(v.state)) resolve(performance.now());
          else if (v?.state === 'error') reject(new Error('the player failed'));
          else if (performance.now() - start > timeoutMs) reject(new Error(`no ${states.join('|')} within ${timeoutMs} ms`));
          else setTimeout(poll, 5);
        };
        poll();
      }),
    [states, timeoutMs, PLAYER] as const,
  );
}

/** Seeks to `ms`, as a drag does, and times it to the seek's end, in the page. */
async function timedSeek(page: Page, ms: number): Promise<number> {
  const started = await page.getByTestId('app-player-seek').evaluate((e: HTMLInputElement, value) => {
    e.value = String(value);
    e.dispatchEvent(new Event('input', { bubbles: true }));
    return performance.now();
  }, ms);
  const done = await untilState(page, ['paused', 'ended']);
  expect((await playerView(page)).position_ms).toBe(ms);
  return done - started;
}

/** The recording's `FrameEnd`s' times (µs), from its records. */
async function frameEnds(page: Page, id: string): Promise<number[]> {
  const response = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/records`, { headers: SAME_ORIGIN, timeout: 60_000 });
  expect(response.status()).toBe(200);
  const reader = new RecordsReader();
  reader.push(new Uint8Array(await response.body()));
  reader.finish();
  return reader
    .take()
    .filter((r) => r.kind === Kind.display && r.payload[0] === 6)
    .map((r) => r.t_us);
}

test('desktop playback: ready, seeks and presents on a 1080p Progressive office recording @play-perf', async ({ page }) => {
  test.setTimeout(600_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await rdpDesktopFor(state, ['--size', '1920x1080', '--codec', 'progressive']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'passthrough');
  expect((await desktopStats(page)).surface).toEqual([1920, 1080]);
  const id = await sessionId(page);
  // The office load: a second xterm under the pointer, its scrollback filled.
  const xterm = spawn('xterm', ['-geometry', '200x45+0+0', '-fa', 'monospace', '-fs', '11', '-e', 'bash', '--noprofile', '--norc'], {
    env: xEnv(v.display),
    stdio: 'ignore',
  });
  children.push(xterm);
  const mapped = spawnSync('timeout', ['10', 'xdotool', 'search', '--sync', '--pid', String(xterm.pid)], { env: xEnv(v.display) });
  expect(mapped.status, "the office xterm didn't map").toBe(0);
  x11(v, 'xdotool', ['mousemove', '960', '500']);
  x11(v, 'xdotool', ['type', '--delay', '20', 'seq 1 3000']);
  x11(v, 'xdotool', ['key', 'Return']);
  x11(v, 'xdotool', ['type', '--delay', '20', 'cat > /dev/null']);
  x11(v, 'xdotool', ['key', 'Return']);
  // Typing at 6 characters a second, Enter every 60; every 5 s, 10 notches up and 10 down.
  const line = 'Salsa passes this desktop through to the browser, which deco';
  const typist = spawn('xdotool', ['type', '--delay', '166', `${line}\n`.repeat(Math.ceil(LOAD_MS / 10_000))], {
    env: xEnv(v.display),
    stdio: 'ignore',
  });
  children.push(typist);
  const end = performance.now() + LOAD_MS;
  await page.waitForTimeout(Math.min(2000, LOAD_MS / 2));
  while (performance.now() < end) {
    x11(v, 'xdotool', ['click', '--repeat', '10', '--delay', '30', '4']);
    x11(v, 'xdotool', ['click', '--repeat', '10', '--delay', '30', '5']);
    await page.waitForTimeout(Math.max(0, Math.min(4400, end - performance.now())));
  }
  typist.kill('SIGTERM');
  await closeRecorded(page, state, 20_000);
  const frames = await frameEnds(page, id);
  expect(frames.length).toBeGreaterThan(out ? 100 : 10);

  const ready: number[] = [];
  const ff: number[] = [];
  const back: number[] = [];
  let presented = 0;
  let passed = 0;
  for (let i = 0; i < OPENS; i++) {
    await page.goto(appUrl(`recordings/${id}`));
    ready.push(await untilState(page, ['ready'], 30_000));
    const d = (await playerView(page)).duration_ms;
    // From 0 to the end: the stream goes on, decoded without drawing.
    ff.push(d / (await timedSeek(page, d)));
    // Back to the middle: a new request, verified again.
    const middle = Math.round(d / 2);
    back.push(await timedSeek(page, middle));
    // 4 s at 1×.
    const before = await playerView(page);
    await page.getByTestId('app-player-toggle').click();
    await page.waitForTimeout(PLAY_MS);
    await page.getByTestId('app-player-toggle').click();
    await untilState(page, ['paused', 'ended'], 10_000);
    const after = await playerView(page);
    presented += after.presents - before.presents;
    passed += frames.filter((t) => t > before.position_ms * 1000 && t <= after.position_ms * 1000).length;
  }
  const ffSorted = [...ff].sort((a, b) => a - b);
  const result = {
    ready_ms: summary(ready),
    ff_x: Math.round(ffSorted[Math.floor(ffSorted.length / 2)]! * 100) / 100,
    seek_back_ms: summary(back),
    presents_ratio: passed === 0 ? 0 : Math.round((presented / passed) * 100) / 100,
    frames: frames.length,
  };
  expect(result.ready_ms.n).toBe(OPENS);
  expect(passed).toBeGreaterThan(0);
  expect(result.presents_ratio).toBeGreaterThan(0);
  if (out) writeFileSync(out, `${JSON.stringify(result)}\n`);
});
