import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, timedDesktopOpen } from './app-helpers.ts';
import { closeSession, desktopQuery, desktopStats, devStats, keyLatencies, now, presents, psnrAgainstXwd } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, summary, xEnv, xwdRgbSha256 } from './desktop-helpers.ts';

// V's performance in Chromium, measured beside rects in one run (each V
// open asks for it, `?egress=v`, which is a vnc open's default too):
// - first frame: 10 opens of a 1024 × 768 testenv over V, from the click to the first present;
// - keys: 60 keys into the xterm over rects, then 60 over V (`x`, then Backspace, alternately),
//   each from its keydown to the first present after it with `refine` false, waiting for each
//   echo and then 50 ms;
// - legibility: on a 1920 × 1080 testenv over V, four screens of text (a full-screen xterm each,
//   showing the first 70 lines of crates/salsa-proto/README.md), each measured once xwd is stable
//   and no present has come for 500 ms (at most 5 s), as the luma PSNR of the canvas against xwd.
// With SALSA_VIDEO_PERF_OUT set, it writes {"first_frame_ms", "rects_key_to_present_ms",
// "v_key_to_present_ms", "v_added_ms", "text_luma_psnr_db": {"min", "screens"}, "encoder"} there
// (checks/25-v-gateway-h264/video-perf.sh; `encoder` is the legibility session's `video.encode.encoder`,
// so a run through the GPU broker says so); without it, it only checks that it ran. In the app:
// each open is from home's link, closed with Close, which goes home.

const OPENS = 10;
const KEYS = 60;

test.use({ viewport: { width: 2100, height: 1400 } });

let desktops: Desktop[] = [];
let xterms: ChildProcess[] = [];

test.afterEach(async () => {
  for (const x of xterms) x.kill('SIGTERM');
  xterms = [];
  for (const d of desktops) await d.done();
  desktops = [];
});

/** The text corpus: each screen an xterm's options and what it shows. */
function corpus(readme: string): { name: string; options: string[]; script: string }[] {
  const head = `head -n 70 '${readme}'`;
  const colours = 'for c in 30 31 32 33 34 35 36 37 90 91 92 93 94 95 96 97; do printf "\\033[%sm colour %s \\033[0m" $c $c; done; echo';
  return [
    { name: 'fixed-bw', options: ['-fn', 'fixed', '-bg', 'white', '-fg', 'black'], script: head },
    { name: 'mono-wb', options: ['-fa', 'monospace', '-fs', '9', '-bg', 'black', '-fg', 'white'], script: head },
    {
      name: 'color-ls',
      options: ['-fa', 'monospace', '-fs', '10', '-bg', 'black', '-fg', 'grey'],
      script: `ls --color=always -la /; ${colours}`,
    },
    { name: 'small-gray', options: ['-fa', 'monospace', '-fs', '7', '-bg', '#f0f0f0', '-fg', '#202020'], script: head },
  ];
}

/** Waits until the X screen is stable: equal twice, 300 ms apart. */
async function xwdStable(d: Desktop): Promise<void> {
  await expect
    .poll(
      async () => {
        const a = xwdRgbSha256(d.vnc).rgbSha256;
        await new Promise((r) => setTimeout(r, 300));
        return xwdRgbSha256(d.vnc).rgbSha256 === a;
      },
      { timeout: 15_000, intervals: [0] },
    )
    .toBe(true);
}

/** Waits until no present has come for 500 ms, at most 5 s. */
async function presentsQuiet(page: Page): Promise<void> {
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    const last = (await presents(page)).at(-1)?.at ?? 0;
    if ((await now(page)) - last >= 500) return;
    await page.waitForTimeout(50);
  }
}

test('V first frame, key-to-present against rects, and text legibility @video-perf', async ({ page }) => {
  test.setTimeout(600_000);
  const state = env('SALSA_E2E_STATE');
  const small = await desktopFor(state);
  desktops.push(small);

  // First frame over V.
  await page.goto(appUrl(desktopQuery('v')));
  const firstFrames: number[] = [];
  for (let i = 0; i < OPENS; i++) {
    firstFrames.push(await timedDesktopOpen(page, small.target));
    expect((await desktopStats(page)).egress).toBe('v');
    if (i < OPENS - 1) await closeSession(page);
  }
  await closeSession(page);

  // Keys over rects, then over V, on the same desktop.
  await page.goto(appUrl(desktopQuery('rects')));
  await timedDesktopOpen(page, small.target);
  expect((await desktopStats(page)).egress).toBe('rects');
  const rects = await keyLatencies(page, KEYS);
  await closeSession(page);
  await page.goto(appUrl(desktopQuery('v')));
  await timedDesktopOpen(page, small.target);
  expect((await desktopStats(page)).egress).toBe('v');
  const v = await keyLatencies(page, KEYS);
  await closeSession(page);

  // Legibility on a 1920 × 1080 desktop.
  const big = await desktopFor(state, ['--size', '1920x1080']);
  desktops.push(big);
  await page.goto(appUrl(desktopQuery('v')));
  await timedDesktopOpen(page, big.target);
  expect((await desktopStats(page)).surface).toEqual([1920, 1080]);
  const readme = path.resolve('..', 'crates', 'salsa-proto', 'README.md');
  expect(readFileSync(readme, 'utf8').length).toBeGreaterThan(0);
  const screens: Record<string, number> = {};
  for (const screen of corpus(readme)) {
    const xterm = spawn(
      'xterm',
      ['-geometry', '200x70+0+0', ...screen.options, '-e', 'sh', '-c', `${screen.script}; exec sleep 600`],
      { env: xEnv(big.vnc.display), stdio: 'ignore' },
    );
    xterms.push(xterm);
    // Mapped first: until then the old screen is as stable as any.
    const mapped = spawnSync('timeout', ['10', 'xdotool', 'search', '--sync', '--pid', String(xterm.pid)], {
      env: xEnv(big.vnc.display),
    });
    expect(mapped.status, `${screen.name}: the xterm didn't map`).toBe(0);
    await xwdStable(big);
    await presentsQuiet(page);
    const db = await psnrAgainstXwd(page, big.vnc);
    expect(db, screen.name).toBeGreaterThan(0);
    // The same picture pixel for pixel is Infinity, which JSON has no number for: 100 says it.
    screens[screen.name] = Math.round(Math.min(db, 100) * 10) / 10;
    xterm.kill('SIGTERM');
    await new Promise((r) => xterm.once('exit', r));
  }
  // Which encoder this run measured: its own salsa encode, or the GPU broker.
  const encoder = ((await devStats(page))['video']?.['encode']?.['encoder'] ?? null) as unknown;
  await closeSession(page);

  const rectsSummary = summary(rects);
  const vSummary = summary(v);
  const report = {
    first_frame_ms: summary(firstFrames),
    rects_key_to_present_ms: rectsSummary,
    v_key_to_present_ms: vSummary,
    v_added_ms: Math.round((vSummary.p50 - rectsSummary.p50) * 10) / 10,
    text_luma_psnr_db: { min: Math.min(...Object.values(screens)), screens },
    encoder,
  };
  expect(report.first_frame_ms.n).toBe(OPENS);
  expect(report.v_key_to_present_ms.n).toBe(KEYS);
  const out = process.env['SALSA_VIDEO_PERF_OUT'];
  if (out) writeFileSync(out, `${JSON.stringify(report)}\n`);
});
