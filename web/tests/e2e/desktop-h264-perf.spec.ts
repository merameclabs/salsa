import { type ChildProcess, spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, timedDesktopOpen } from './app-helpers.ts';
import { closeSession, desktopQuery, desktopStats, devStats, sessionId } from './desktop-app-helpers.ts';
import { type Desktop, TICKS_PER_SECOND, type Vnc, cpuTicks, env, framePid, rdpDesktopFor, renderers, xEnv } from './desktop-helpers.ts';

// H.264 passthrough's cost in Chromium (`measure pt_h264`), on the Video
// server. A 1920 × 1080 AVC420 desktop (the patched shadow server) plays ffplay's testsrc2 (640 ×
// 360, 30 fps) over its xterm, opened over passthrough; after 3 s, for 15 s: the renderer processes'
// CPU (the display worker decodes and uploads there; SwiftShader's GPU process apart), the views'
// decode times and the presents a second from the page's stats, salsa frame's CPU (its OpenH264),
// and the AVC420 bytes the host sent. Then the same video on a 1920 × 1080 Progressive desktop, for
// its bytes. With SALSA_H264_PERF_OUT set it writes the JSON object checks/36-h-264-passthrough-and-the/h264-perf.sh reads; without
// it, a short version (3 s of video, no Progressive) checks that it runs.

const out = process.env['SALSA_H264_PERF_OUT'];
const WARM_MS = 3000;
const WINDOW_MS = out ? 15_000 : 3000;

test.use({ viewport: { width: 2100, height: 1400 } });

let desktop: Desktop | undefined;
let players: ChildProcess[] = [];

test.afterEach(async () => {
  for (const p of players) p.kill('SIGTERM');
  players = [];
  await desktop?.done();
  desktop = undefined;
});

/** ffplay's testsrc2 on the testenv's display, over its xterm. */
async function playVideo(v: Vnc): Promise<void> {
  const child = spawn(
    'ffplay',
    ['-loglevel', 'quiet', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30', '-left', '300', '-top', '200'],
    { env: { ...xEnv(v.display), SDL_VIDEODRIVER: 'x11' }, stdio: 'ignore' },
  );
  players.push(child);
  await new Promise((resolve) => setTimeout(resolve, 1000));
  expect(child.exitCode, 'ffplay stopped').toBeNull();
}

/** The codec's bytes the host has sent so far, from the session's dev stats. */
async function codecBytes(page: Page, codec: string): Promise<number> {
  return ((await devStats(page, env('SALSA_VIDEO_URL')))['gfx']['codec_bytes'][codec] as number | undefined) ?? 0;
}

/** Opens a 1920 × 1080 testenv of `args` on the Video server over passthrough, with the video. */
async function opened(page: Page, args: string[]): Promise<{ v: Vnc; id: string }> {
  desktop = await rdpDesktopFor(env('SALSA_E2E_VIDEO_STATE'), ['--size', '1920x1080', ...args], {
    probe: ['--profile', 'video'],
  });
  await page.goto(appUrl(desktopQuery('passthrough'), env('SALSA_VIDEO_URL')));
  await timedDesktopOpen(page, desktop.target);
  expect((await desktopStats(page)).egress).toBe('passthrough');
  await playVideo(desktop.vnc);
  await page.waitForTimeout(WARM_MS);
  return { v: desktop.vnc, id: await sessionId(page) };
}

test('AVC420 passthrough client cost at 1080p @h264-perf', async ({ page }) => {
  test.setTimeout(300_000);
  const { id } = await opened(page, ['--codec', 'avc420', '--gfx-reset']);
  expect((await desktopStats(page)).passthrough!.codecs['avc420'] ?? 0).toBeGreaterThan(0);
  const pids = await renderers(page);
  expect(pids.length).toBeGreaterThan(0);
  const frame = framePid(id);
  expect(frame, "salsa frame's process").toBeGreaterThan(0);
  const before = (await desktopStats(page)).passthrough!;
  const [r0, f0, b0, t0] = [cpuTicks(pids), cpuTicks([frame]), await codecBytes(page, 'avc420'), performance.now()];
  await page.waitForTimeout(WINDOW_MS);
  const [r1, f1, b1, t1] = [cpuTicks(pids), cpuTicks([frame]), await codecBytes(page, 'avc420'), performance.now()];
  const after = (await desktopStats(page)).passthrough!;
  const seconds = (t1 - t0) / 1000;
  const pct = (dt: number) => Math.round((dt / TICKS_PER_SECOND / seconds) * 1000) / 10;
  const kbps = (bytes: number, s: number) => Math.round(((bytes * 8) / 1000 / s) * 10) / 10;
  const result: Record<string, unknown> = {
    client_cpu_pct: pct(r1 - r0),
    decode_ms: after.h264.decode_ms,
    fps: Math.round(((after.frames - before.frames) / seconds) * 10) / 10,
    frame_cpu_pct: pct(f1 - f0),
    avc_kbps: kbps(b1 - b0, seconds),
    views: after.h264.views - before.h264.views,
    lag_max: after.h264.lag_max,
    acceleration: after.h264.acceleration,
  };
  expect(after.h264.decoders).toBe(1);
  expect(after.h264.views).toBeGreaterThan(before.h264.views);
  expect(result['fps'] as number).toBeGreaterThan(0);
  await closeSession(page);
  if (!out) return;
  for (const p of players) p.kill('SIGTERM');
  players = [];
  await desktop?.done();
  desktop = undefined;

  // The same video on a Progressive desktop: its bytes over the same window.
  await opened(page, ['--codec', 'progressive']);
  const [p0, s0] = [await codecBytes(page, 'progressive'), performance.now()];
  await page.waitForTimeout(WINDOW_MS);
  const [p1, s1] = [await codecBytes(page, 'progressive'), performance.now()];
  const progressive = kbps(p1 - p0, (s1 - s0) / 1000);
  result['progressive_kbps'] = progressive;
  result['bytes_ratio'] = Math.round(((result['avc_kbps'] as number) / progressive) * 1000) / 1000;
  await closeSession(page);
  writeFileSync(out, `${JSON.stringify(result)}\n`);
});
