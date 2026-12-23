import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { type Browser, expect, firefox, test } from '@playwright/test';

// L1T3 on V's watch rung: the browsers' WebCodecs decode
// the watch rung's stream as the edge sends a congested watcher it, with the middle layer missed,
// each kept access unit to the picture the whole stream decodes to. The page that decodes it is
// tools/walk/watch-layers.html, which a person's browser (Safari, say) opens too;
// its stream is testdata/av1/watch-l1t3.bin: AV1, which the gateway makes. And, with
// `?codec=h264`, testdata/h264/watch-l1t3.bin: what a gateway built with its own H.264 sends a
// browser that decodes no AV1. Here, Chromium's and Firefox's software decoders
// (and a hardware one where the browser has it, which the reference machine doesn't).

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
/** An https origin of the test's own: a secure context, for WebCodecs, with no server. */
const ORIGIN = 'https://watch-layers.test';

type Check = { stream: string; ok: boolean; detail: string };
type Result = { ok: boolean; error?: string; codec: string; layers: string; decoders: { acceleration: string; supported: boolean; checks: Check[] }[] };

/** Firefox's environment with H.264 in WebCodecs: the dev shell's `ffmpeg`'s libavcodec on its
 * library path, which it decodes H.264 with (as tools/harness/firefox-media.mjs gives the
 * harness's Firefox, which a test outside web/ can't import). */
function firefoxH264Env(): Record<string, string> {
  const ffmpeg = execFileSync('sh', ['-c', 'command -v ffmpeg'], { encoding: 'utf8' }).trim();
  const lib = /libavcodec\.so\.\d+ => (\S+)/.exec(execFileSync('ldd', [ffmpeg], { encoding: 'utf8' }))?.[1];
  if (!lib) throw new Error(`${ffmpeg} links no libavcodec: Firefox would have no H.264`);
  const env = Object.fromEntries(Object.entries(process.env).filter((e): e is [string, string] => e[1] !== undefined));
  return { ...env, LD_LIBRARY_PATH: [path.dirname(lib), env.LD_LIBRARY_PATH].filter(Boolean).join(':') };
}

/** The page's result in `browser`; the decoders it ran are annotated. */
async function watchLayers(browser: Browser, name: string, codec: 'av1' | 'h264' = 'av1'): Promise<Result> {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.route(`${ORIGIN}/**`, (route) => {
      const path = new URL(route.request().url()).pathname;
      if (path === '/') return route.fulfill({ path: `${REPO}tools/walk/watch-layers.html`, contentType: 'text/html' });
      if (path === `/testdata/${codec}/watch-l1t3.bin`) return route.fulfill({ body: readFileSync(`${REPO}testdata/${codec}/watch-l1t3.bin`) });
      return route.abort();
    });
    await page.goto(`${ORIGIN}/${codec === 'h264' ? '?codec=h264' : ''}`);
    await expect(page).toHaveTitle('done', { timeout: 30_000 });
    const result = (await page.evaluate('window.watchLayers')) as Result;
    const decoded = result.decoders.filter((d) => d.supported).map((d) => d.acceleration);
    test.info().annotations.push({ type: name, description: `decoded with ${decoded.join(' and ') || 'nothing'}` });
    return result;
  } finally {
    await context.close();
  }
}

function expectDecoded(result: Result, codec: RegExp = /^av01\.0\.\d{2}M\.08$/) {
  expect(result.error).toBeUndefined();
  expect(result.codec).toMatch(codec);
  expect(result.layers, "the stream's layers from the IDR").toBe('0212'.repeat(8));
  const software = result.decoders.find((d) => d.acceleration === 'prefer-software');
  expect(software?.supported, `a software decoder of ${result.codec}`).toBe(true);
  for (const d of result.decoders) {
    for (const c of d.checks) expect(c, `${d.acceleration}: ${c.stream}`).toMatchObject({ ok: true });
    if (d.supported) expect(d.checks.map((c) => c.stream)).toEqual(['the whole stream', 'the base layer alone', 'middle layers missed']);
  }
  expect(result.ok).toBe(true);
}

test("Chromium's WebCodecs decode the watch rung's L1T3 with the middle layer missed", async ({ browser }) => {
  expectDecoded(await watchLayers(browser, 'Chromium'));
});

test("Firefox's WebCodecs decode the watch rung's L1T3 with the middle layer missed", async () => {
  // AV1 as Firefox ships: no library of the system's.
  const browser = await firefox.launch();
  try {
    expectDecoded(await watchLayers(browser, 'Firefox'));
  } finally {
    await browser.close();
  }
});

test("Chromium's and Firefox's WebCodecs decode an H.264 watch rung's L1T3 with the middle layer missed", async ({ browser }) => {
  expectDecoded(await watchLayers(browser, 'Chromium', 'h264'), /^avc1\.[0-9a-f]{6}$/);
  const other = await firefox.launch({ env: firefoxH264Env() });
  try {
    expectDecoded(await watchLayers(other, 'Firefox', 'h264'), /^avc1\.[0-9a-f]{6}$/);
  } finally {
    await other.close();
  }
});
