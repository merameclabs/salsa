import type { ChildProcess } from 'node:child_process';

import { type Page, expect, test } from '@playwright/test';

import { hookOf } from './app-helpers.ts';
import {
  clickXterm,
  desktopStats,
  devStats,
  egressShown,
  openDesktop,
  patchesMatch,
  psnrAtLeast,
  setVisibility,
} from './desktop-app-helpers.ts';
import { type Desktop, type Vnc, env, fileHolds, patchesOn, rdpDesktopFor, typeKeys } from './desktop-helpers.ts';

// H.264 passthrough and the Video profile, on the fifth `--dev` server
// (`[rdp] h264_decoder = "openh264"`: a build with Salsa's own H.264, global-setup.ts says which;
// the lean session's test is on the lean server, the build that ships, which relays its host's
// H.264 and decodes none of it), each target probed as Video (`salsa rdp probe --profile video
// --epoch`, which stores that its host allows AVC). Each test has a testenv of its own:
// AVC420 from the patched shadow server (`--codec avc420 --gfx-reset`), or AVC444v2 from the stock
// one. The colour patches are two flat xterms, light grey and pure red, whose centres
// must match the X screen within ±6 a channel in what the page shows.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;
let patches: ChildProcess[] = [];

test.afterEach(async () => {
  for (const p of patches) p.kill('SIGTERM');
  patches = [];
  await desktop?.done();
  desktop = undefined;
});

async function opened(page: Page, args: string[]): Promise<Vnc> {
  desktop = await rdpDesktopFor(env('SALSA_E2E_VIDEO_STATE'), args, { probe: ['--profile', 'video'] });
  await openDesktop(page, desktop.target, undefined, '', env('SALSA_VIDEO_URL'));
  await egressShown(page, 'passthrough');
  return desktop.vnc;
}

test('an AVC420 desktop passes H.264 through to the page', async ({ page }) => {
  const v = await opened(page, ['--codec', 'avc420', '--gfx-reset']);
  await patchesOn(v, patches);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.codecs['avc420'] ?? 0, { timeout: 10_000 }).toBeGreaterThan(0);
  const h264 = (await desktopStats(page)).passthrough!.h264;
  expect(h264.decoders).toBe(1);
  expect(h264.codec).toMatch(/^avc1\.42c0[0-9a-f]{2}$/);
  expect((await devStats(page, env('SALSA_VIDEO_URL')))['video']['profile']).toBe('video');
  await clickXterm(page);
  await typeKeys(page, 'echo avc > avc.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'avc.txt', 'avc', 3000);
  await psnrAtLeast(page, v, 33);
  await expect.poll(() => patchesMatch(page, v), { timeout: 10_000 }).toBe(true);
});

test('an AVC444 desktop draws its main view', async ({ page }) => {
  const v = await opened(page, ['--codec', 'avc444']);
  await patchesOn(v, patches);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.codecs['avc444v2'] ?? 0, { timeout: 10_000 }).toBeGreaterThan(0);
  await expect.poll(async () => (await desktopStats(page)).passthrough!.h264.aux, { timeout: 10_000 }).toBeGreaterThan(0);
  expect((await desktopStats(page)).passthrough!.h264.main).toBeGreaterThan(0);
  await psnrAtLeast(page, v, 33);
  await expect.poll(() => patchesMatch(page, v), { timeout: 10_000 }).toBe(true);
});

test('a full primary on H.264 returns to passthrough at the next Epoch with a new decoder', async ({ page }) => {
  const v = await opened(page, ['--codec', 'avc420', '--gfx-reset']);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.h264.decoders ?? 0, { timeout: 10_000 }).toBe(1);
  await setVisibility(page, 'hidden', 500);
  await page.waitForTimeout(1500);
  await setVisibility(page, null);
  await egressShown(page, 'passthrough', 5000);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.h264.decoders ?? 0, { timeout: 5000 }).toBe(1);
  await expect
    .poll(async () => (await devStats(page, env('SALSA_VIDEO_URL')))['gfx']['h264']['idr'] as number, { timeout: 5000 })
    .toBeGreaterThanOrEqual(2);
  await clickXterm(page);
  await typeKeys(page, 'echo back > back.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'back.txt', 'back', 3000);
  await psnrAtLeast(page, v, 33);
});

test('a reclaimed H.264 decoder loses the picture, and the primary comes back at the next Epoch', async ({ page }) => {
  const v = await opened(page, ['--codec', 'avc420', '--gfx-reset']);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.h264.decoders ?? 0, { timeout: 10_000 }).toBe(1);
  await hookOf(page).reclaimDecoder();
  await expect.poll(async () => (await desktopStats(page)).lost, { timeout: 5000 }).toBe(1);
  await egressShown(page, 'passthrough', 5000);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  await psnrAtLeast(page, v, 33);
});

test('a lean Video session draws H.264, and comes back from away and a lost picture at Epochs of its own', async ({ page }) => {
  // A lean target of a host that resets as Video takes the Video
  // profile by full's rule, with no salsa frame to decode it: on a server with no H.264 decoder
  // of its own (the lean server has no `[rdp] h264_decoder`), whose probe counted the host's
  // views and drew none.
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'), ['--codec', 'avc420', '--gfx-reset'], { lean: true, probe: ['--profile', 'video'] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  await expect.poll(async () => (await desktopStats(page)).passthrough?.codecs['avc420'] ?? 0, { timeout: 10_000 }).toBeGreaterThan(0);
  const stats = await devStats(page, url);
  expect(stats['video']['class']).toBe('lean');
  expect(stats['video']['profile']).toBe('video');
  expect(stats['video']['frame']).toBeNull();
  await psnrAtLeast(page, v, 33);
  // Away: the page's H.264 decoder goes; back, an Epoch brings a new one.
  await setVisibility(page, 'hidden', 500);
  await page.waitForTimeout(1500);
  await setVisibility(page, null);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.h264.decoders ?? 0, { timeout: 5000 }).toBe(1);
  await psnrAtLeast(page, v, 33);
  // A reclaimed decoder: Lost, and the next Epoch.
  await hookOf(page).reclaimDecoder();
  await expect.poll(async () => (await desktopStats(page)).lost, { timeout: 5000 }).toBe(1);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(3);
  await egressShown(page, 'passthrough');
  await clickXterm(page);
  await typeKeys(page, 'echo lean-avc > lean-avc.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'lean-avc.txt', 'lean-avc', 3000);
  await psnrAtLeast(page, v, 33);
  const after = await devStats(page, url);
  expect(after['video']['epochs']['forced']).toBe(2);
  expect(after['gfx']['h264']['idr']).toBeGreaterThanOrEqual(3);
});

test('a target its probe never asked as Video runs the Text profile', async ({ page }) => {
  // The profile follows the target's stored readiness, not the server.
  desktop = await rdpDesktopFor(env('SALSA_E2E_VIDEO_STATE'), ['--codec', 'avc420', '--gfx-reset']);
  await openDesktop(page, desktop.target, undefined, '', env('SALSA_VIDEO_URL'));
  await egressShown(page, 'passthrough');
  await expect.poll(async () => (await desktopStats(page)).passthrough?.codecs['planar'] ?? 0, { timeout: 10_000 }).toBeGreaterThan(0);
  const stats = await devStats(page, env('SALSA_VIDEO_URL'));
  expect(stats['video']['profile']).toBe('text');
  expect(stats['video']['epochs']['mode']).toBe('off');
  expect((await desktopStats(page)).passthrough!.codecs['avc420'] ?? 0).toBe(0);
});
