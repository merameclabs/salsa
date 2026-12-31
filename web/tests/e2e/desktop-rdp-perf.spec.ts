import { writeFileSync } from 'node:fs';

import { expect, test } from '@playwright/test';

import { appUrl, timedDesktopOpen } from './app-helpers.ts';
import { closeSession, desktopQuery, desktopStats, keyLatencies } from './desktop-app-helpers.ts';
import { type Desktop, env, rdpDesktopFor, summary } from './desktop-helpers.ts';

// An RDP desktop's performance in Chromium (`measure rdp`):
// - first frame: 10 opens of a 1024 × 768 testenv, from the click to the first present;
// - keys: 60 keys into the xterm (`x`, then Backspace, alternately), each from its keydown to the
//   first present after it that isn't a refinement, waiting for each echo, then 50 ms.
// With SALSA_RDP_PERF_OUT set, it writes {"first_frame_ms", "key_to_present_ms"} there
// (checks/26-rdp-desktop/rdp-perf.sh); without it, it only checks that it ran. In the app:
// each open is from home's link, closed with Close, which goes home.

const OPENS = 10;
const KEYS = 60;

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('RDP first frame and key-to-present over V @rdp-perf', async ({ page }) => {
  test.setTimeout(300_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  // The rdp metrics stay V's: this page asks for V (rdp opens over passthrough by
  // default).
  await page.goto(appUrl(desktopQuery('v')));
  const firstFrames: number[] = [];
  for (let i = 0; i < OPENS; i++) {
    firstFrames.push(await timedDesktopOpen(page, desktop.target));
    expect((await desktopStats(page)).egress).toBe('v');
    if (i < OPENS - 1) await closeSession(page);
  }
  const keys = await keyLatencies(page, KEYS);
  await closeSession(page);
  const report = { first_frame_ms: summary(firstFrames), key_to_present_ms: summary(keys) };
  expect(report.first_frame_ms.n).toBe(OPENS);
  expect(report.key_to_present_ms.n).toBe(KEYS);
  const out = process.env['SALSA_RDP_PERF_OUT'];
  if (out) writeFileSync(out, `${JSON.stringify(report)}\n`);
});
