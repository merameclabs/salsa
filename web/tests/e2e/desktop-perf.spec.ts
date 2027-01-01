import { writeFileSync } from 'node:fs';

import { expect, test } from '@playwright/test';

import { appUrl, timedDesktopOpen } from './app-helpers.ts';
import { closeSession, desktopQuery, desktopStats, keyLatencies, sessionId as sessionOf } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, summary } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

// The desktop's performance in Chromium, against a 1024 × 768 testenv with
// no password: 10 opens, from the click on the target to the first present; 60 keys into the
// xterm (`x`, then Backspace, alternately), each from its keydown to the first present after it;
// then the adapter's PSS. With SALSA_DESKTOP_PERF_OUT set, it writes {"first_frame_ms",
// "key_to_present_ms", "adapter_pss_mb"} there (checks/24-vnc-desktop/perf.sh); without it, it only runs. In the
// app: each open is from home's link, closed with Close, which goes home.

const OPENS = 10;
const KEYS = 60;

// The 1024 × 768 desktop below the app's banner and the session's bar, whole in the viewport.
test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('desktop first frame and key-to-present latency @desktop-perf', async ({ page }) => {
  test.setTimeout(180_000);
  const state = process.env['SALSA_E2E_STATE'];
  if (!state) throw new Error('SALSA_E2E_STATE is unset: global-setup.ts sets it');
  desktop = await desktopFor(state);
  // Over rects: the lossless stream, which desktop-video-perf.spec.ts compares V with.
  await page.goto(appUrl(desktopQuery('rects')));

  const firstFrames: number[] = [];
  for (let i = 0; i < OPENS; i++) {
    firstFrames.push(await timedDesktopOpen(page, desktop.target));
    if (i < OPENS - 1) await closeSession(page);
  }
  const sessionId = await sessionOf(page);
  expect((await desktopStats(page)).surface).toEqual([1024, 768]);

  // Keys into the xterm, each waiting for its echo's present (rects presents are never
  // refinements).
  const keys = await keyLatencies(page, KEYS);

  const stats = await page.request.get(`${salsaUrl()}/api/dev/sessions/${sessionId}/stats`);
  expect(stats.ok()).toBe(true);
  const { pss_kb } = (await stats.json()) as { pss_kb: number | null };
  expect(typeof pss_kb).toBe('number');
  const out = process.env['SALSA_DESKTOP_PERF_OUT'];
  const report = {
    first_frame_ms: summary(firstFrames),
    key_to_present_ms: summary(keys),
    adapter_pss_mb: Math.round(((pss_kb ?? 0) / 1024) * 10) / 10,
  };
  if (out) writeFileSync(out, `${JSON.stringify(report)}\n`);
  await closeSession(page);
});
