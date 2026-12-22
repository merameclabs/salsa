import type { ChildProcess } from 'node:child_process';

import { expect, test } from '@playwright/test';

import { clickXterm, desktopStats, devStats, egressShown, openDesktop, pixelsEqualXwd } from './desktop-app-helpers.ts';
import { type Desktop, env, fileHolds, rdpDesktopFor, typeKeys, x11 } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { SlowLink } from './link-helpers.ts';
import { playVideo } from './live-view-helpers.ts';

// A `full` primary on a person's slow link
// (tools/harness/link, over WSS, which the link carries) in the app. Each test has a testenv of its
// own whose shadow server resets its graphics pipeline in-channel (`--gfx-reset`, Planar), so the
// gateway forces the Epoch that brings the page back from V (desktop-epochs.spec.ts's way back).

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;
let link: SlowLink | undefined;
let video: ChildProcess | undefined;

test.afterEach(async () => {
  video?.kill();
  video = undefined;
  try {
    link?.stop();
  } finally {
    link = undefined;
    await desktop?.done();
    desktop = undefined;
  }
});

// A video on the desktop at 300 kbit/s is more than ack shaping can bring the host's stream down
// to: 3 s of it and the primary goes to V, its own encoder paced to the link. The link back at full
// speed and the screen still, 30 s of that and the forced Epoch brings it back to passthrough.
// Nothing reads the dev stats while it waits: the hub looks at the link on its own.
test('a weak link sends a passthrough primary to V, and a healthy one brings it back at an Epoch', async ({ page }) => {
  test.setTimeout(240_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--gfx-reset'], { probe: [] });
  const v = desktop.vnc;
  link = SlowLink.start('page', salsaUrl(), '--delay', '20');
  await openDesktop(page, desktop.target, undefined, '?transport=wss', link.base);
  await egressShown(page, 'passthrough');
  expect((await devStats(page))['video']['degraded']['count']).toBe(0);

  video = await playVideo(v);
  link.set('--down', '300');
  await egressShown(page, 'v', 30_000);
  const weak = (await devStats(page))['video'];
  expect(weak['degraded']['count']).toBe(1);
  expect(weak['degraded']['since_ms']).not.toBeNull();
  expect(weak['primary']).toBeNull();

  // Healthy again: the link at full speed, and the screen still. The xterm takes the focus back
  // from the video's window.
  const stopped = new Promise((done) => video?.once('exit', done));
  video.kill();
  await stopped;
  video = undefined;
  x11(v, 'xdotool', ['search', '--class', 'XTerm', 'windowfocus', '--sync']);
  link.set('--down', '0');
  const back = Date.now();
  try {
    await egressShown(page, 'passthrough', 120_000);
  } catch (e) {
    // What held it on V: the link's health, the opener's slot and the rung's key frames.
    const st = (await devStats(page))['video'];
    const native = st['rungs']['native'];
    throw new Error(`${String(e)}\n${JSON.stringify({ degraded: st['degraded'], epochs: st['epochs'], slots: st['slots'], rate: native['rate'], key_frames: native['key_frames'] })}`);
  }
  expect(Date.now() - back, 'no return within the 30 s of a healthy link').toBeGreaterThan(30_000);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  const stats = (await devStats(page))['video'];
  expect(stats['epochs']['forced']).toBe(1);
  expect(stats['degraded']['count']).toBe(1);
  expect(stats['degraded']['since_ms']).toBeNull();
  expect(stats['epochs']['last_forced_ms'] - stats['degraded']['last_ms']).toBeGreaterThanOrEqual(30_000);
  await clickXterm(page);
  await typeKeys(page, 'echo returned-from-v > rv.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'rv.txt', 'returned-from-v', 3000);
  await pixelsEqualXwd(page, v);
});
