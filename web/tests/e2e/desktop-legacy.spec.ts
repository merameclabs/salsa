import { expect, type Page, test } from '@playwright/test';

import { appUrl, hookOf } from './app-helpers.ts';
import { clickXterm, desktopRgb, desktopStats, devStats, egressShown, openDesktop } from './desktop-app-helpers.ts';
import {
  addRdpTarget,
  type Desktop,
  env,
  fileHolds,
  lumaPsnr,
  rdpDesktopFor,
  removeTarget,
  salsaCli,
  typeKeys,
  uniqueName,
  type Vnc,
  xwdRgb,
} from './desktop-helpers.ts';

// Legacy RDP hosts (`design/display-and-media.md` §2.7): a host that draws without the graphics
// pipeline, as xrdp 0.9 does, sends Bitmap Updates. `testenv rdp --codec legacy` is FreeRDP's shadow
// server with GFX, RemoteFX and NSCodec off: it sends RDP 6.0 planar bitmaps. The adapter relays them
// as SWP's `bitmap` codec, which only `salsa frame` draws, so the session is served as V, the opener
// too, though this suite's Chrome asks for passthrough. Its desktop is the size the page asked for
// (the shadow server's Demand Active says so, and it sends no resize without the graphics pipeline),
// and its X screen of 1024 × 768 is drawn at the top left: the rest stays black. With `--tls` it
// offers TLS alone, no NLA, as xrdp does: a target with `--auth tls` signs in there (xrdp hosts).
//
// RemoteFX and NSCodec: Salsa advertises both bitmap codecs. `--codec legacy-rfx` and `legacy-nsc`
// are the shadow server without the graphics pipeline sending RemoteFX or NSCodec surface bits
// (Stream Surface Bits between frame markers, which the adapter acknowledges); `--codec cavideo` is
// the shadow server with the graphics pipeline sending RemoteFX inside it (CAVIDEO). Each is relayed
// as SWP's `remotefx` or `nscodec`, which only `salsa frame` draws: served as V. The shadow server
// sends NSCodec only to a client whose fast-path updates may be over 0x3F0000 bytes, which this
// suite's desktop, of over 252 64-pixel tiles, makes it. A lean session advertises neither codec (it
// has no `salsa frame`): the CAVIDEO host sends it Planar, served over passthrough.

test.use({ viewport: { width: 1400, height: 1300 } });

/** Legible: the luma PSNR asked of the canvas against xwd, as desktop-rdp.spec.ts asks. */
const PSNR_DB = 40;

let desktop: Desktop | undefined;

/** The luma PSNR of the session's picture's top left, the X screen's size, against the X screen;
 * -Infinity until the picture covers it. */
async function screenPsnr(page: Page, v: Vnc): Promise<number> {
  const shown = await desktopRgb(page);
  const x = xwdRgb(v);
  if (shown === null || shown.width < x.width || shown.height < x.height) return -Infinity;
  const rgb = Buffer.from(shown.rgb, 'base64');
  const top = Buffer.alloc(x.width * x.height * 3);
  for (let y = 0; y < x.height; y++) rgb.copy(top, y * x.width * 3, y * shown.width * 3, (y * shown.width + x.width) * 3);
  return lumaPsnr(top, x.rgb);
}

async function screenAtLeast(page: Page, v: Vnc, db: number): Promise<void> {
  await expect.poll(() => screenPsnr(page, v), { timeout: 10_000, intervals: [100, 200, 300, 500] }).toBeGreaterThanOrEqual(db);
}

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a legacy rdp host without the graphics pipeline is served over V and takes typing', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'legacy']);
  const v = desktop.vnc;
  // No egress asked: the page asks for passthrough, and the server gives V.
  await openDesktop(page, desktop.target);
  await egressShown(page, 'v');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('v');
  const [width, height] = stats.surface ?? [0, 0];
  expect(width).toBeGreaterThanOrEqual(1024);
  expect(height).toBeGreaterThanOrEqual(768);
  await screenAtLeast(page, v, PSNR_DB);
  // The adapter's counts: the host's bitmaps, all RDP 6.0 planar at the client's 32 bpp.
  const legacy = (await devStats(page))['legacy'];
  expect(legacy?.frames).toBeGreaterThan(0);
  expect(legacy?.bitmaps?.planar).toBeGreaterThan(0);
  await clickXterm(page);
  await typeKeys(page, 'echo typed-over-legacy > l.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'l.txt', 'typed-over-legacy', 3000);
  // What the typing drew reaches the picture too.
  await screenAtLeast(page, v, PSNR_DB);
});

test('a host without NLA opens with the tls opt-in, and refuses a target that asks for NLA', async ({ page }) => {
  // xrdp hosts: TLS alone and Bitmap Updates, as xrdp 0.9 serves. The pin is checked before the
  // account goes in the Client Info PDU.
  const rdp = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'legacy', '--tls'], { flags: ['--auth', 'tls'] });
  desktop = rdp;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'v');
  await screenAtLeast(page, desktop.vnc, PSNR_DB);
  expect((await devStats(page))['login']?.mechanism).toBe('tls');
  await clickXterm(page);
  await typeKeys(page, 'echo typed-without-nla > t.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desktop.vnc, 't.txt', 'typed-without-nla', 3000);
  // The same host as an NLA target: it never falls back to TLS alone.
  const nla = uniqueName('rdp');
  addRdpTarget(env('SALSA_E2E_STATE'), nla, rdp.vnc);
  try {
    await page.goto(appUrl(`targets/${nla}`));
    await expect(page.getByTestId('app-session-status')).toHaveText('Failed');
    await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'target_unsupported');
  } finally {
    removeTarget(env('SALSA_E2E_STATE'), nla);
    salsaCli(['secret', 'remove', `${nla}-pw`], env('SALSA_E2E_STATE'));
  }
});

test('a lean target whose host draws without the graphics pipeline fails, target_unsupported', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'legacy'], { lean: true });
  await page.goto(appUrl(`targets/${desktop.target}`));
  await expect(page.getByTestId('app-session-status')).toHaveText('Failed');
  const error = page.getByTestId('app-session-error');
  await expect(error).toHaveAttribute('data-code', 'target_unsupported');
  // It says why, and what follows: not the sign-in other servers lack (NLA).
  await expect(error).toHaveText(
    'The target’s remote desktop server draws without the graphics pipeline, which only a full session shows, and this connection’s sessions are lean. Salsa opens its sessions full from now on: reopen it.',
  );
  expect((await hookOf(page).state())?.session).toBeNull();
  // xrdp hosts: the server noted the host, and the target's next session opens full, over V.
  await page.getByRole('button', { name: 'Reopen' }).click();
  await egressShown(page, 'v');
  await screenAtLeast(page, desktop.vnc, PSNR_DB);
});

/** The adapter's legacy counts, polled until `key` of its surface bits counts. */
async function surfaceBits(page: Page, key: 'remotefx' | 'nscodec'): Promise<Record<string, any>> {
  await expect.poll(async () => (await devStats(page))['legacy']?.surface_bits?.[key] ?? 0, { timeout: 10_000 }).toBeGreaterThan(0);
  return (await devStats(page))['legacy'];
}

for (const [codec, key] of [
  ['legacy-rfx', 'remotefx'],
  ['legacy-nsc', 'nscodec'],
] as const) {
  test(`a legacy host's ${key} surface bits are served over V, acknowledged, and take typing`, async ({ page }) => {
    desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', codec]);
    const v = desktop.vnc;
    await openDesktop(page, desktop.target);
    await egressShown(page, 'v');
    expect((await desktopStats(page)).egress).toBe('v');
    await screenAtLeast(page, v, PSNR_DB);
    // Its surface bits, in frame markers the adapter acknowledges once salsa frame has them: no
    // bitmap, and the host never waits on an ack.
    const legacy = await surfaceBits(page, key);
    expect(legacy.bitmaps).toEqual({ interleaved: 0, planar: 0, uncompressed: 0 });
    await expect.poll(async () => (await devStats(page))['legacy']?.acks ?? 0, { timeout: 5000 }).toBeGreaterThan(0);
    await clickXterm(page);
    await typeKeys(page, `echo typed-over-${key} > s.txt`);
    await page.keyboard.press('Enter');
    await fileHolds(v, 's.txt', `typed-over-${key}`, 3000);
    await screenAtLeast(page, v, PSNR_DB);
  });
}

test('a GFX host that sends RemoteFX inside the graphics pipeline is served over V, and takes typing', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'cavideo']);
  const v = desktop.vnc;
  // The page asks for passthrough; the session opens over passthrough, and goes on over V from the
  // host's first RemoteFX payload, which no browser draws.
  await openDesktop(page, desktop.target);
  await egressShown(page, 'v');
  await screenAtLeast(page, v, PSNR_DB);
  const gfx = (await devStats(page))['gfx'];
  expect(gfx?.codecs?.['remotefx']).toBeGreaterThan(0);
  expect((await devStats(page))['legacy']).toBeNull();
  await clickXterm(page);
  await typeKeys(page, 'echo typed-over-cavideo > c.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'c.txt', 'typed-over-cavideo', 3000);
  await screenAtLeast(page, v, PSNR_DB);
  // It stays on V: no browser draws what comes next either.
  expect((await desktopStats(page)).egress).toBe('v');
});

test('a lean target on a host that sends RemoteFX inside the graphics pipeline stays on passthrough', async ({ page }) => {
  // A lean session advertises no RemoteFX bitmap codec, so the host sends what a browser draws: the
  // lean session opens, and stays, on passthrough, with no RemoteFX.
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'cavideo'], { lean: true });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await screenAtLeast(page, v, PSNR_DB);
  const gfx = (await devStats(page))['gfx'];
  expect(gfx?.codecs?.['planar']).toBeGreaterThan(0);
  expect(gfx?.codecs?.['remotefx']).toBeUndefined();
  await clickXterm(page);
  await typeKeys(page, 'echo typed-on-a-lean-session > n.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'n.txt', 'typed-on-a-lean-session', 3000);
  await screenAtLeast(page, v, PSNR_DB);
  expect((await desktopStats(page)).egress).toBe('passthrough');
});
