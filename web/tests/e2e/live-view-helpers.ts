// Helpers for the live view's e2e tests: the stand-in MCP Apps host, started per test
// against the suite's `salsa serve --dev`, and the live view inside it (host page → sandbox
// proxy → the view's iframe).

import { type ChildProcess, spawn } from 'node:child_process';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Frame, type Page, expect } from '@playwright/test';

import { type Vnc, env, lumaPsnr, xEnv, xwdRgb } from './desktop-helpers.ts';

const HERE = path.dirname(fileURLToPath(import.meta.url));

/** The view's test hook. */
export interface LiveStats {
  phase: 'connecting' | 'live' | 'ended' | 'error';
  kind: string | null;
  egress: 'v' | 'stills';
  lease: { state: string; role: string } | null;
  request: { kind: string; reason: string } | null;
  held: boolean;
  pictures: number;
  frames: number;
  keyframes: number;
  stills: number;
  first_picture_ms: number | null;
}

/** A running stand-in host. */
export interface AppsHost {
  url: string;
  stop(): Promise<void>;
}

/** Starts `node web/tests/apps-host/serve.ts` against the suite's server. */
export async function startHost(): Promise<AppsHost> {
  const child = spawn(
    process.execPath,
    [
      path.join(HERE, '..', 'apps-host', 'serve.ts'),
      '--state',
      env('SALSA_E2E_STATE'),
      '--dev-bin',
      env('SALSA_E2E_DEV_BIN'),
    ],
    { stdio: ['ignore', 'pipe', 'inherit'] },
  );
  const url = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('apps-host printed nothing in 15 s')), 15_000);
    child.once('exit', (code) => reject(new Error(`apps-host exited (${code})`)));
    createInterface({ input: child.stdout! }).once('line', (l) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      const m = /^apps-host: (http:\/\/127\.0\.0\.1:\d+\/)$/.exec(l);
      if (m === null) reject(new Error(`apps-host printed ${l}`));
      else resolve(m[1]!);
    });
  });
  return {
    url,
    stop: async () => {
      if (child.exitCode !== null) return;
      const gone = new Promise((r) => child.once('exit', r));
      child.kill('SIGTERM');
      await gone;
    },
  };
}

/** Opens the host's page, `query` added, and waits until it listed the tools. */
export async function openHost(page: Page, host: AppsHost, query = ''): Promise<void> {
  await page.goto(`${host.url}${query}`);
  await expect(page.locator('body[data-ready="true"]')).toHaveCount(1, { timeout: 15_000 });
}

/** Calls `tool` with `args` through the host, as the model would: the result. */
export function hostCall(page: Page, tool: string, args: Record<string, unknown>): Promise<Record<string, any>> {
  return page.evaluate(([t, a]) => (window as any).__host.call(t, a), [tool, args] as const);
}

/** The links the views asked the host to open. */
export function hostOpened(page: Page): Promise<string[]> {
  return page.evaluate(() => (window as any).__host.opened());
}

/** The live view of the `n`th call of `tool` (newest first): the view's own frame, inside the
 * call's sandbox proxy. */
export async function viewFrame(page: Page, tool: string, n = 0): Promise<Frame> {
  const iframe = page.locator(`li.call[data-tool="${tool}"] iframe.call-view`).nth(n);
  await expect(iframe).toHaveCount(1, { timeout: 15_000 });
  let found: Frame | null = null;
  await expect
    .poll(
      async () => {
        const proxy = await (await iframe.elementHandle())?.contentFrame();
        const inner = proxy?.childFrames()[0];
        if (inner === undefined) return false;
        const hooked = await inner.evaluate(() => typeof (window as any).__salsaLiveView === 'object').catch(() => false);
        if (hooked) found = inner;
        return hooked;
      },
      { timeout: 15_000 },
    )
    .toBe(true);
  return found!;
}

export function liveStats(view: Frame): Promise<LiveStats> {
  return view.evaluate(() => (window as any).__salsaLiveView.stats());
}

/** The view's canvas as RGB bytes, and its size. */
async function canvasRgb(view: Frame): Promise<{ width: number; height: number; rgb: Buffer } | null> {
  const shown = await view.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="live-canvas"]');
    if (canvas === null || canvas.width === 0) return null;
    const data = canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height).data;
    const rgb = new Uint8Array((data.length / 4) * 3);
    for (let i = 0, o = 0; i < data.length; i += 4, o += 3) {
      rgb[o] = data[i]!;
      rgb[o + 1] = data[i + 1]!;
      rgb[o + 2] = data[i + 2]!;
    }
    let s = '';
    for (let i = 0; i < rgb.length; i += 0x8000) s += String.fromCharCode(...rgb.subarray(i, i + 0x8000));
    return { width: canvas.width, height: canvas.height, rgb: btoa(s) };
  });
  return shown === null ? null : { width: shown.width, height: shown.height, rgb: Buffer.from(shown.rgb, 'base64') };
}

/** Waits until the view's canvas matches the X screen to at least `db` of luma PSNR. */
export async function viewPsnrAtLeast(view: Frame, v: Vnc, db: number, timeout = 10_000): Promise<void> {
  await expect
    .poll(
      async () => {
        const shown = await canvasRgb(view);
        const x = xwdRgb(v);
        if (shown === null || shown.width !== x.width || shown.height !== x.height) return -Infinity;
        return lumaPsnr(shown.rgb, x.rgb);
      },
      { timeout, intervals: [100, 200, 300, 500] },
    )
    .toBeGreaterThanOrEqual(db);
}

/** ffplay's testsrc2 (640 × 360, 30 fps) on the testenv's display, until it is killed. */
export async function playVideo(v: Vnc): Promise<ChildProcess> {
  const child = spawn(
    'ffplay',
    ['-loglevel', 'quiet', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30', '-left', '200', '-top', '150'],
    { env: { ...xEnv(v.display), SDL_VIDEODRIVER: 'x11' }, stdio: 'ignore' },
  );
  await new Promise((resolve) => setTimeout(resolve, 1000));
  expect(child.exitCode, 'ffplay stopped').toBeNull();
  return child;
}
