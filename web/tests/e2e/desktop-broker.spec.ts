import { type ChildProcess, spawn } from 'node:child_process';

import { expect, test } from '@playwright/test';

import { closeSession, desktopRgb, desktopStats, devStats, egressShown, openDesktop } from './desktop-app-helpers.ts';
import { type Desktop, type Vnc, desktopFor, env, x11, xEnv, xwdRgb } from './desktop-helpers.ts';

// The GPU encode broker, on the e2e setup's `broker` server, whose `[gpu]` is the
// software stand-in: people's desktops there are encoded by `salsa broker` instead of a `salsa
// encode` of their own, as BT.601 at limited range (NVENC's conversion), which V's VideoConfig says
// and the page's decoder honours. The openers ask for V (`?egress=v`): on the loopback, a LAN, a
// vnc open's default moves to passthrough a moment in, which the broker doesn't encode.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktops: Desktop[] = [];
let blocks: ChildProcess[] = [];

test.afterEach(async () => {
  for (const b of blocks) b.kill();
  blocks = [];
  for (const d of desktops) await d.done();
  desktops = [];
});

async function brokerDesktop(): Promise<Desktop> {
  const d = await desktopFor(env('SALSA_E2E_BROKER_STATE'));
  desktops.push(d);
  return d;
}

/** Six solid blocks: flat xterms of these backgrounds, 12 × 6 characters, in a row. */
const BLOCKS = [
  ['salsa-block-black', '#000000'],
  ['salsa-block-white', '#ffffff'],
  ['salsa-block-red', '#ff0000'],
  ['salsa-block-green', '#00ff00'],
  ['salsa-block-blue', '#0000ff'],
  ['salsa-block-grey', '#808080'],
] as const;

function windows(v: Vnc, name: string): string[] {
  return x11(v, 'xdotool', ['search', '--name', name], true).toString().split('\n').filter(Boolean);
}

/** Opens the blocks on the testenv's display, below its own xterm. */
async function blocksOn(v: Vnc): Promise<void> {
  BLOCKS.forEach(([title, bg], i) => {
    blocks.push(
      spawn('xterm', ['-T', title, '-bg', bg, '-geometry', `12x6+${20 + i * 160}+520`, '-e', 'sleep', '600'], {
        env: xEnv(v.display),
        stdio: 'ignore',
      }),
    );
  });
  await expect.poll(() => BLOCKS.every(([title]) => windows(v, title).length > 0), { timeout: 10_000 }).toBe(true);
}

/** The mean of each channel over the 16 × 16 block centred at (cx, cy) of an RGB picture. */
function blockMean(rgb: Uint8Array, width: number, cx: number, cy: number): number[] {
  const sum = [0, 0, 0];
  for (let y = cy - 8; y < cy + 8; y++) {
    for (let x = cx - 8; x < cx + 8; x++) {
      for (let c = 0; c < 3; c++) sum[c]! += rgb[(y * width + x) * 3 + c]!;
    }
  }
  return sum.map((s) => s / 256);
}

/** True when each block's centre in what the page shows is within 8 of the X screen's in R, G
 * and B; else what differs. */
async function blocksMatch(page: import('@playwright/test').Page, v: Vnc): Promise<string | true> {
  const shown = await desktopRgb(page);
  const x = xwdRgb(v);
  if (shown === null || shown.width !== x.width || shown.height !== x.height) return "no picture of the screen's size";
  const pixels = Buffer.from(shown.rgb, 'base64');
  for (const [title] of BLOCKS) {
    const id = windows(v, title)[0]!;
    const geo = Object.fromEntries(
      x11(v, 'xdotool', ['getwindowgeometry', '--shell', id])
        .toString()
        .split('\n')
        .filter((l) => l.includes('='))
        .map((l) => l.split('=') as [string, string]),
    );
    const cx = Number(geo['X']) + Math.floor(Number(geo['WIDTH']) / 2);
    const cy = Number(geo['Y']) + Math.floor(Number(geo['HEIGHT']) / 2);
    const got = blockMean(pixels, x.width, cx, cy);
    const want = blockMean(x.rgb, x.width, cx, cy);
    if (got.some((g, c) => Math.abs(g - want[c]!) > 8)) {
      return `${title}: the page shows ${got.map((n) => n.toFixed(1))}, the X screen ${want.map((n) => n.toFixed(1))}`;
    }
  }
  return true;
}

test("a desktop over V through the GPU broker shows the X screen's colours", async ({ page }) => {
  const d = await brokerDesktop();
  await blocksOn(d.vnc);
  await openDesktop(page, d.target, 'v', '', env('SALSA_BROKER_URL'));
  await egressShown(page, 'v');
  // The broker encodes it, at BT.601 limited range, and the page's decoder says so.
  const encode = (await devStats(page, env('SALSA_BROKER_URL')))['video']['encode'];
  expect(encode['encoder']['kind']).toBe('broker');
  expect(encode['encoder']['backend']).toBe('software');
  expect(encode['color']).toBe('bt601-limited');
  await expect.poll(async () => (await desktopStats(page)).video?.color, { timeout: 10_000 }).toBe('bt601-limited');
  // After refinement, each block's centre is the X screen's colour.
  await expect.poll(() => blocksMatch(page, d.vnc), { timeout: 15_000 }).toBe(true);
});

test('desktops share one GPU broker, and its surfaces are zeroed before reuse', async ({ page, browser }) => {
  const encodeOf = async (p: import('@playwright/test').Page) =>
    (await devStats(p, env('SALSA_BROKER_URL')))['video']['encode'] as Record<string, any>;
  const first = await brokerDesktop();
  const second = await brokerDesktop();
  const third = await brokerDesktop();
  await openDesktop(page, first.target, 'v', '', env('SALSA_BROKER_URL'));
  await egressShown(page, 'v');
  await expect.poll(async () => (await encodeOf(page))['frames'], { timeout: 10_000 }).toBeGreaterThan(0);
  const one = await encodeOf(page);
  expect(one['encoder']['kind']).toBe('broker');

  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  try {
    const other = await context.newPage();
    await openDesktop(other, second.target, 'v', '', env('SALSA_BROKER_URL'));
    await egressShown(other, 'v');
    await expect.poll(async () => (await encodeOf(other))['frames'], { timeout: 10_000 }).toBeGreaterThan(0);
    const two = await encodeOf(other);
    // One broker for both.
    expect(two['encoder']['kind']).toBe('broker');
    expect(two['pid']).toBe(one['pid']);
    expect(two['broker']['sessions']).toBeGreaterThanOrEqual(2);
    const zeroed = two['broker']['surfaces']['zeroed'] as number;

    // The first closes: its surface goes back to the pool. A third desktop takes it, zeroed.
    await closeSession(page);
    await expect
      .poll(async () => (await encodeOf(other))['broker']['surfaces']['free'] as number, { timeout: 10_000 })
      .toBeGreaterThanOrEqual(1);
    const page3 = await context.newPage();
    await openDesktop(page3, third.target, 'v', '', env('SALSA_BROKER_URL'));
    await egressShown(page3, 'v');
    await expect.poll(async () => (await encodeOf(page3))['frames'], { timeout: 10_000 }).toBeGreaterThan(0);
    const three = await encodeOf(page3);
    expect(three['pid']).toBe(one['pid']);
    expect(three['broker']['surfaces']['zeroed']).toBeGreaterThan(zeroed);
  } finally {
    await context.close();
  }
});
