import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect, test } from '@playwright/test';

import { hookOf } from './app-helpers.ts';
import { composeWith, replayPage } from './desktop-app-helpers.ts';
import { gfxReplay, gfxReplayWith, h264DevBin, lumaPsnr } from './desktop-helpers.ts';

// Real Windows hosts' recordings: the interop matrix's fixtures, in
// testdata/rdp/gfx/hosts/, drawn by the page's compositor as salsa frame draws them. The lossless and
// Progressive ones (the Text profile) frame by frame and bit for bit, as the passthrough fixtures are; the
// H.264 ones within T8's decoder tolerance, since the page decodes H.264 with WebCodecs and salsa frame
// with openh264.
//
// One test for each fixture, so that each has the suite's deadline to itself. All of a profile's
// fixtures in one test were 20 s of work on an idle machine against that deadline's 30 s, and went
// past it whenever the other slot was building. They run one after another (the `default` mode,
// not the suite's `fullyParallel`): each is seconds of software WebGL and codecs on every core it
// can get, and three at once on the 4 cores slow each other threefold.

/** T8's tolerance for H.264: the luma PSNR of the page's last picture against salsa
 * frame's. */
const H264_DB = 33;

interface Fixture {
  file: string;
  cell: string;
  probe: string;
  profile: 'text' | 'video';
  codecs: string[];
}

const hosts = fileURLToPath(new URL('../../../testdata/rdp/gfx/hosts/', import.meta.url));
const fixtures = (JSON.parse(readFileSync(path.join(hosts, 'manifest.json'), 'utf8')) as { fixtures: Fixture[] }).fixtures;
const isH264 = (f: Fixture) => f.codecs.some((c) => c.startsWith('avc'));

/** `salsa-dev gfx replay` of a fixture in its profile, with these options: its report. */
const replay = (f: Fixture, ...options: string[]) => gfxReplay(path.join(hosts, f.file), '--profile', f.profile, ...options);

test.describe.configure({ mode: 'default' });

const text = fixtures.filter((f) => f.profile === 'text');
const h264 = fixtures.filter(isH264);

/** Runs `body` with a scratch directory, removed afterwards. */
async function withScratch(body: (dir: string) => Promise<void>): Promise<void> {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'salsa-hosts-'));
  try {
    await body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** The replay page's target, removed after each test. */
let removeTarget: (() => void) | undefined;
test.afterEach(() => {
  removeTarget?.();
  removeTarget = undefined;
});

test("the manifest lists the Windows hosts' fixtures: four or more Text ones, and one or more with H.264", () => {
  expect(text.length).toBeGreaterThanOrEqual(4);
  expect(h264.length).toBeGreaterThanOrEqual(1);
});

for (const f of text) {
  test(`the compositor equals salsa frame frame by frame on the Windows hosts' Text fixtures: ${f.file}`, async ({ page }) => {
    await withScratch(async (dir) => {
      removeTarget = await replayPage(page);
      const out = path.join(dir, `${f.file}.swpd`);
      const report = replay(f, '--frames', '--swp', out);
      expect(report.ended, f.file).toBe('end');
      expect(report.frames?.length ?? 0, f.file).toBeGreaterThan(0);
      const swpd = readFileSync(out).toString('base64');
      const result = await hookOf(page).replayDisplay(swpd);
      expect(result.error, f.file).toBeNull();
      expect(result.lastRgb, f.file).toBeNull();
      expect(result.shas, f.file).toEqual(report.frames!.map((x) => x.sha256));
    });
  });
}

for (const f of h264) {
  test(`the Windows hosts' H.264 fixtures draw within 33 dB of salsa frame in the page: ${f.file}`, async ({ page }) => {
    await withScratch(async (dir) => {
      removeTarget = await replayPage(page, true);
      const out = path.join(dir, `${f.file}.swpd`);
      const rgb = path.join(dir, `${f.file}.rgb`);
      // salsa frame's picture of H.264 is a build with its decoder's (desktop-helpers.ts).
      const report = gfxReplayWith(h264DevBin(), path.join(hosts, f.file), '--profile', f.profile, '--swp', out, '--rgb', rgb);
      expect(report.ended, f.file).toBe('end');
      const swpd = readFileSync(out).toString('base64');
      const result = await hookOf(page).replayDisplay(swpd, { lastRgb: true });
      expect(result.error, f.file).toBeNull();
      expect(result.shas.length, f.file).toBeGreaterThan(0);
      expect(result.lastRgb, f.file).not.toBeNull();
      const want = readFileSync(rgb);
      const got = Buffer.from(result.lastRgb!.rgb, 'base64');
      expect(result.lastRgb!.width * result.lastRgb!.height * 3, f.file).toBe(want.length);
      expect(lumaPsnr(got, want), f.file).toBeGreaterThanOrEqual(H264_DB);
    });
  });
}

// The same fixtures through the 2D compositor (compositor2d.ts), which draws passthrough where the
// browser renders WebGL in software.

for (const f of text) {
  test(`the 2D compositor equals salsa frame frame by frame on the Windows hosts' Text fixtures: ${f.file}`, async ({ page }) => {
    await withScratch(async (dir) => {
      await composeWith(page, '2d');
      removeTarget = await replayPage(page);
      const out = path.join(dir, `${f.file}.swpd`);
      const report = replay(f, '--frames', '--swp', out);
      expect(report.ended, f.file).toBe('end');
      expect(report.frames?.length ?? 0, f.file).toBeGreaterThan(0);
      const swpd = readFileSync(out).toString('base64');
      const result = await hookOf(page).replayDisplay(swpd);
      expect(result.error, f.file).toBeNull();
      expect(result.shas, f.file).toEqual(report.frames!.map((x) => x.sha256));
    });
  });
}

for (const f of h264) {
  test(`the Windows hosts' H.264 fixtures draw within 33 dB of salsa frame through the 2D compositor: ${f.file}`, async ({ page }) => {
    await withScratch(async (dir) => {
      await composeWith(page, '2d');
      removeTarget = await replayPage(page, true);
      const out = path.join(dir, `${f.file}.swpd`);
      const rgb = path.join(dir, `${f.file}.rgb`);
      const report = gfxReplayWith(h264DevBin(), path.join(hosts, f.file), '--profile', f.profile, '--swp', out, '--rgb', rgb);
      expect(report.ended, f.file).toBe('end');
      const swpd = readFileSync(out).toString('base64');
      const result = await hookOf(page).replayDisplay(swpd, { lastRgb: true });
      expect(result.error, f.file).toBeNull();
      expect(result.shas.length, f.file).toBeGreaterThan(0);
      expect(result.lastRgb, f.file).not.toBeNull();
      const want = readFileSync(rgb);
      const got = Buffer.from(result.lastRgb!.rgb, 'base64');
      expect(result.lastRgb!.width * result.lastRgb!.height * 3, f.file).toBe(want.length);
      expect(lumaPsnr(got, want), f.file).toBeGreaterThanOrEqual(H264_DB);
    });
  });
}
