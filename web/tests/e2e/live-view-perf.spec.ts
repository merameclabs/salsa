import { randomBytes } from 'node:crypto';
import { writeFileSync } from 'node:fs';

import { type ChildProcess } from 'node:child_process';

import { expect, test } from '@playwright/test';

import { type Desktop, desktopFor, env, summary } from './desktop-helpers.ts';
import { type AppsHost, hostCall, liveStats, openHost, playVideo, startHost, viewFrame } from './live-view-helpers.ts';

// The live view's performance in Chromium, in the stand-in MCP Apps host:
// a 1024 × 768 vnc testenv playing ffplay's testsrc2.
// - first picture: 12 views, each a new session_open call's view (the call before it removed),
//   `first_picture_ms` from the tool result's arrival in the view to its first picture: the ticket
//   call through the host, the handshake, the Join and the join still;
// - frame rate: one view over 10 s, pictures drawn a second, decoded on the iframe's main thread.
// With SALSA_LIVE_PERF_OUT set, it writes {"first_picture_ms": {"n", "p50", "p95"}, "fps"} there
// (checks/46-lite-viewer-mcp-apps-embed/perf.sh); without it, it only checks that it ran.

const VIEWS = 12;
const FPS_SECONDS = 10;

test.use({ viewport: { width: 1300, height: 1200 } });

let desktop: Desktop | undefined;
let host: AppsHost | undefined;
let player: ChildProcess | undefined;

test.afterEach(async () => {
  player?.kill('SIGTERM');
  player = undefined;
  await host?.stop();
  host = undefined;
  await desktop?.done();
  desktop = undefined;
});

test('live view first picture and frame rate @live-view-perf', async ({ page }) => {
  test.setTimeout(240_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  player = await playVideo(desktop.vnc);
  host = await startHost();
  await openHost(page, host);
  const openKey = `live-perf-${randomBytes(4).toString('hex')}`;
  const firsts: number[] = [];
  let handle = '';
  for (let i = 0; i < VIEWS; i++) {
    const opened = await hostCall(page, 'session_open', { target: desktop.target, open_key: openKey });
    expect(opened['isError'], JSON.stringify(opened)).toBe(false);
    handle = opened['structuredContent']['handle'] as string;
    const view = await viewFrame(page, 'session_open', 0);
    await expect.poll(async () => (await liveStats(view)).first_picture_ms, { timeout: 15_000 }).not.toBeNull();
    firsts.push((await liveStats(view)).first_picture_ms!);
    // The view goes: the host tears it down, and the next call's view is the only one.
    if (i < VIEWS - 1) {
      await page.locator('li.call .call-remove').first().click();
      await expect(page.locator('li.call iframe.call-view')).toHaveCount(0);
    }
  }
  // The frame rate of the last view, once it is live.
  const view = await viewFrame(page, 'session_open', 0);
  await expect.poll(async () => (await liveStats(view)).keyframes, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  const before = await liveStats(view);
  const started = Date.now();
  await page.waitForTimeout(FPS_SECONDS * 1000);
  const after = await liveStats(view);
  const fps = Math.round(((after.pictures - before.pictures) / ((Date.now() - started) / 1000)) * 10) / 10;
  expect(after.phase).toBe('live');
  await hostCall(page, 'session_close', { handle });
  const result = { first_picture_ms: summary(firsts), fps };
  console.log(JSON.stringify(result));
  const out = process.env['SALSA_LIVE_PERF_OUT'];
  if (out !== undefined && out !== '') writeFileSync(out, JSON.stringify(result));
  expect(firsts.length).toBe(VIEWS);
});
