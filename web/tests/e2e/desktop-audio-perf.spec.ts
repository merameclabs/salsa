import { readFileSync, writeFileSync } from 'node:fs';
import type { ChildProcess } from 'node:child_process';

import { type Page, expect, test } from '@playwright/test';

import { clickToPlay, closeSession, desktopAudio, devStats, openDesktop } from './desktop-app-helpers.ts';
import { type Desktop, type Rdp, env, playTone, rdpDesktopFor, stopTone, summary } from './desktop-helpers.ts';

// `38.audio`'s measure: on an rdp testenv with `--audio`, `salsa-dev tone --burst-ms 200
// --every-ms 1000` plays 25 bursts of 1 kHz into the FIFO over WebTransport, then again over WSS.
// Each onset the page's worklet heard is paired with the last `salsa-audio: onset` line in the
// shadow server's log before it, within 1 s, and the first three pairs are left out: the latency
// from the host's onset to the worklet's. Then a steady 10 s tone over WebTransport gives the
// underruns, the received bitrate and the adapter's CPU (its dev stats' `cpu_ms`). Both clocks are
// this machine's wall clock (CLOCK_REALTIME, and `performance.timeOrigin + performance.now()`).
// With SALSA_AUDIO_PERF_OUT set it writes its JSON there (checks/38-audio-and-datagrams/audio-perf.sh). In the app:
// each page is the desktop's deep link with `?transport=`.

test.use({ viewport: { width: 1400, height: 1300 } });

const out = process.env['SALSA_AUDIO_PERF_OUT'];
const BURSTS = 25;
const EVERY_MS = 1000;
const LEFT_OUT = 3;
const STEADY_MS = 10_000;

let desktop: Desktop | undefined;
let tone: ChildProcess | undefined;

test.afterEach(async () => {
  stopTone(tone);
  tone = undefined;
  await desktop?.done();
  desktop = undefined;
});

/** The shadow server's onsets so far, in ms of the wall clock. */
function hostOnsets(rdp: Rdp): number[] {
  const log = readFileSync(rdp.log_file, 'utf8');
  return [...log.matchAll(/salsa-audio: onset at (\d+) us/g)].map((m) => Number(m[1]) / 1000);
}

/** Plays the bursts and waits for them: the latencies of the pairs, the first three left out. */
async function bursts(page: Page, rdp: Rdp): Promise<number[]> {
  const pageBefore = (await desktopAudio(page)).onsets.length;
  const hostBefore = hostOnsets(rdp).length;
  tone = playTone(rdp, ['--hz', '1000', '--burst-ms', '200', '--every-ms', String(EVERY_MS), '--ms', String((BURSTS + 1) * EVERY_MS)]);
  await new Promise<void>((resolve) => tone!.once('exit', () => resolve()));
  // The last burst's way to the worklet.
  await page.waitForTimeout(1000);
  const heard = (await desktopAudio(page)).onsets.slice(pageBefore);
  const host = hostOnsets(rdp).slice(hostBefore);
  const pairs: number[] = [];
  for (const at of heard) {
    const before = host.filter((h) => h <= at && at - h <= 1000);
    if (before.length > 0) pairs.push(at - before.at(-1)!);
  }
  return pairs.slice(LEFT_OUT);
}

test('audio latency, underruns and bitrate @audio-perf', async ({ page }) => {
  test.setTimeout(240_000);
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--audio']);
  desktop = d;
  const rdp = d.vnc;

  // Over WebTransport.
  await openDesktop(page, d.target, undefined, '?transport=webtransport');
  await clickToPlay(page);
  const wt = await bursts(page, rdp);
  expect((await desktopAudio(page)).transport).toBe('webtransport');

  // A steady tone: underruns, the bitrate, the adapter's CPU.
  tone = playTone(rdp, ['--hz', '1000', '--ms', String(STEADY_MS + 3000)]);
  await expect.poll(async () => (await desktopAudio(page)).played_ms, { timeout: 10_000 }).toBeGreaterThan(0);
  await page.waitForTimeout(1500);
  const a0 = await desktopAudio(page);
  const s0 = await devStats(page);
  await page.waitForTimeout(STEADY_MS);
  const a1 = await desktopAudio(page);
  const s1 = await devStats(page);
  stopTone(tone);
  const underruns = a1.underruns - a0.underruns;
  const kbps = Math.round(((a1.bytes - a0.bytes) * 8) / STEADY_MS * 10) / 10;
  const cpu = Math.round(((Number(s1['cpu_ms']) - Number(s0['cpu_ms'])) / STEADY_MS) * 1000) / 10;

  // Over WSS: a new page on the same desktop.
  await closeSession(page);
  await openDesktop(page, d.target, undefined, '?transport=wss');
  await clickToPlay(page);
  const wss = await bursts(page, rdp);
  expect((await desktopAudio(page)).transport).toBe('wss');

  const result = {
    webtransport: { latency_ms: summary(wt), underruns, kbps },
    wss: { latency_ms: summary(wss) },
    adapter_cpu_pct: cpu,
  };
  console.log(JSON.stringify(result));
  if (out) writeFileSync(out, `${JSON.stringify(result)}\n`);
  expect(wt.length).toBeGreaterThan(0);
  expect(wss.length).toBeGreaterThan(0);
});
