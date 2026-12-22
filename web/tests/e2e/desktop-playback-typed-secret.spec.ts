// The desktop player greys the field an agent's type_secret typed into,
// on the `--dev` server: the dev agent opens a desktop
// over MCP and types a vault secret into its xterm's prompt line, which the dev user confirms. The
// raw recording shows the echo as the xterm drew it; the recording's page plays it with the field
// a flat grey from the typing on, as the agent's screens had it, and not before. Then the xterm
// scrolls the field away, and the edge marks where its blank ended: greyed until there, played or
// seeked to, and not after.
//
// A secret typed at a `read -r` on the xterm's last line,
// whose echo the next lines then scroll up. The agent's next screen greys the echo where it is
// (and the field, moved with its line), and the recording marks it (`secret_blanks`): the player
// and the Video tab grey it there too, and not the field's old place, the new prompt.

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { Kind, RecordsReader } from '../../packages/client/src/records.ts';

import { appUrl, playerHook } from './app-helpers.ts';
import { heldOf, pageApi } from './app-inbox-helpers.ts';
import { agentRecording, recordingState } from './app-recordings-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { playerView } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, pngRgb, salsaCli, xtermCell } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

test.use({ viewport: { width: 1400, height: 1300 } });

const PLAYER = 'app-player-element';
/** The edge's grey (salsa frame's `BLANK_RGB`). */
const GREY = [0x40, 0x40, 0x40];
const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

let desktop: Desktop | undefined;
let handle: string | undefined;
let secret: string | undefined;
test.afterEach(async ({ page }) => {
  if (handle !== undefined) await devMcp(page, 'session_close', { handle }).catch(() => {});
  if (secret !== undefined && desktop !== undefined) salsaCli(['secret', 'remove', secret], desktop.state);
  await desktop?.done();
  desktop = undefined;
  handle = undefined;
  secret = undefined;
});

/** Sets the seek bar to `ms`, as a drag does, and waits until the seek is over. */
async function seekTo(page: Page, ms: number): Promise<void> {
  await page.getByTestId('app-player-seek').evaluate((e: HTMLInputElement, value) => {
    e.value = String(value);
    e.dispatchEvent(new Event('input', { bubbles: true }));
  }, ms);
  await expect.poll(async () => (await playerView(page)).state, { timeout: 30_000 }).toMatch(/^(paused|ended)$/);
  expect((await playerView(page)).position_ms).toBe(ms);
}

/** The RGB a person sees at the desktop's pixel (`x`, `y`) in the player: its page pixel's. */
async function seen(page: Page, x: number, y: number): Promise<number[]> {
  const canvas = page.getByTestId(PLAYER).locator('[data-testid=desktop-canvas]:not([hidden]), [data-testid=desktop-gl]:not([hidden])');
  const box = (await canvas.boundingBox())!;
  const stats = (await playerHook(page).desktopStats()) as { surface: [number, number] | null };
  const k = box.width / stats.surface![0];
  const png = await page.screenshot({ clip: { x: Math.floor(box.x + x * k), y: Math.floor(box.y + y * k), width: 1, height: 1 } });
  return [...pngRgb(png).rgb.subarray(0, 3)];
}

const isGrey = (rgb: number[]) => rgb.every((c, i) => Math.abs(c - GREY[i]!) <= 2);

/** The recording's `event` records named `name`: their times (µs) and JSON. */
async function events(page: Page, id: string, name: string): Promise<{ t_us: number; v: Record<string, unknown> }[]> {
  const response = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/records`, { headers: SAME_ORIGIN });
  expect(response.status()).toBe(200);
  const reader = new RecordsReader();
  reader.push(new Uint8Array(await response.body()));
  reader.finish();
  return reader
    .take()
    .filter((r) => r.kind === Kind.event)
    .map((r) => ({ t_us: r.t_us, v: JSON.parse(new TextDecoder().decode(r.payload)) as Record<string, unknown> }))
    .filter((e) => e.v['event'] === name);
}

/** The times (µs) of the recording's `event` records named `name`. */
async function eventTimes(page: Page, id: string, name: string): Promise<number[]> {
  return (await events(page, id, name)).map((e) => e.t_us);
}

/** Opens the dev agent's desktop session on `desktop`, with a typeable vault secret: its handle,
 * recording and the secret's ref. */
async function openWithSecret(page: Page, d: Desktop, key: string): Promise<{ handle: string; id: string; ref: string }> {
  const ref = `${d.target}-otp`;
  const value = `Otp${randomBytes(6).toString('hex')}`;
  expect(salsaCli(['secret', 'set', ref, '--target', d.target, '--typeable'], d.state, value).status).toBe(0);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const opened = await devMcp(page, 'session_open', { target: d.target, open_key: `${key}-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  return { handle, id: agentRecording(handle), ref };
}

/** Types `ref` into `region` as the dev agent, the dev user confirming it first. */
async function typeSecret(page: Page, handle: string, ref: string, region: object): Promise<void> {
  const act = { handle, space: 'screen', return: 'none', actions: [{ type: 'type_secret', ref, region }] };
  const held = heldOf(await devMcp(page, 'act', act));
  expect((await pageApi(page, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' })).status).toBe(200);
  const typed = await devMcp(page, 'act', act);
  expect(typed.isError, JSON.stringify(typed.sc)).toBe(false);
}

/** Runs the dev agent's act of `actions`, returning no screen. */
async function act(page: Page, handle: string, actions: object[]): Promise<void> {
  const acted = await devMcp(page, 'act', { handle, return: 'none', actions });
  expect(acted.isError, JSON.stringify(acted.sc)).toBe(false);
}

const inside = (r: { x: number; y: number; width: number; height: number }, p: { x: number; y: number }) =>
  p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height;

test('a desktop recording plays with the field a type_secret typed into greyed from the typing on @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  secret = `${desktop.target}-otp`;
  const value = `Otp${randomBytes(6).toString('hex')}`;
  expect(salsaCli(['secret', 'set', secret, '--target', desktop.target, '--typeable'], state, value).status).toBe(0);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const opened = await devMcp(page, 'session_open', { target: desktop.target, open_key: `typed-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  const id = agentRecording(handle);
  expect((await devMcp(page, 'observe', { handle })).isError).toBe(false);
  // The field: the xterm's prompt line, its first 40 cells, in screen pixels.
  const [c0, c1, r1] = [xtermCell(desktop.vnc, 0, 0), xtermCell(desktop.vnc, 1, 0), xtermCell(desktop.vnc, 0, 1)];
  const [cw, ch] = [c1.x - c0.x, r1.y - c0.y];
  const region = { x: Math.round(c0.x - cw / 2), y: Math.round(c0.y - ch / 2), width: Math.round(40 * cw), height: Math.round(ch) };
  const act = { handle, space: 'screen', return: 'none', actions: [{ type: 'type_secret', ref: secret, region }] };
  const held = heldOf(await devMcp(page, 'act', act));
  expect((await pageApi(page, 'POST', `/me/approvals/${held.id}`, { decision: 'confirm' })).status).toBe(200);
  // A while of the xterm as it was, before the typing.
  await page.waitForTimeout(1000);
  const typed = await devMcp(page, 'act', act);
  expect(typed.isError, JSON.stringify(typed.sc)).toBe(false);
  // The echo is drawn and recorded.
  await page.waitForTimeout(1500);
  // The line killed and the xterm scrolled a screen and more: the field is gone, and the next
  // screen the agent takes finds it so.
  const scroll = {
    handle,
    return: 'none',
    actions: [
      { type: 'key', keys: 'ctrl+u' },
      { type: 'type', text: 'seq -f line-%g-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx 60\n' },
    ],
  };
  const scrolled = await devMcp(page, 'act', scroll);
  expect(scrolled.isError, JSON.stringify(scrolled.sc)).toBe(false);
  await page.waitForTimeout(1500);
  expect((await devMcp(page, 'observe', { handle })).isError).toBe(false);
  await page.waitForTimeout(1000);
  expect((await devMcp(page, 'session_close', { handle })).isError).toBe(false);
  handle = undefined;
  await recordingState(page, id, 'complete');

  const [typedAt] = await eventTimes(page, id, 'secret_typed');
  const ends = await eventTimes(page, id, 'secret_field_gone');
  expect(ends).toHaveLength(1);
  const goneAt = ends[0]!;

  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const duration = (await playerView(page)).duration_ms;
  // The echo's first character, after the prompt's two: a cell of the field the xterm drew in.
  const echo = xtermCell(desktop.vnc, 3, 0);
  const callAt = async (text: string) => Number(await page.getByTestId('app-recording-call').filter({ hasText: text }).getAttribute('data-t-ms'));
  // At the scroll's call: the field greyed, wherever the player draws it, and the echo where
  // `salsa frame` found it once typed.
  await seekTo(page, await callAt('#5 act'));
  expect((await playerView(page)).blanked).toContainEqual(region);
  await expect.poll(async () => isGrey(await seen(page, echo.x, echo.y)), { timeout: 5000 }).toBe(true);
  // Beside it, the desktop as drawn.
  expect(isGrey(await seen(page, echo.x, region.y + region.height + ch))).toBe(false);
  // From its end mark and the screen's mark after it (nothing greyed) on, which come after the
  // screen's last change, nothing is greyed: on in the same stream, and at the end.
  const greyedNoMore = Math.max(goneAt, ...(await eventTimes(page, id, 'secret_blanks')));
  for (const ms of [Math.ceil(greyedNoMore / 1000), duration]) {
    await seekTo(page, ms);
    expect((await playerView(page)).blanked, `at ${ms} ms`).toEqual([]);
    expect(isGrey(await seen(page, echo.x, echo.y)), `at ${ms} ms`).toBe(false);
  }
  // Before the typing, at its call (a seek back, which reads the records again): the xterm as
  // it was, nothing greyed.
  await seekTo(page, await callAt('#4 act'));
  expect((await playerView(page)).blanked).toEqual([]);
  const before = await seen(page, echo.x, echo.y);
  expect(before.every((c) => c > 200), String(before)).toBe(true);
  // Just after the typing's mark, before the screen showed the echo: greyed already.
  await seekTo(page, Math.ceil(typedAt! / 1000));
  expect((await playerView(page)).blanked).toEqual([region]);
  // Played through from the typing: greyed as it passes, and no longer once the end mark has.
  await seekTo(page, await callAt('#4 act'));
  await page.getByTestId('app-player-toggle').click();
  await expect.poll(async () => (await playerView(page)).blanked, { intervals: [100] }).toContainEqual(region);
  await expect.poll(async () => isGrey(await seen(page, echo.x, echo.y)), { timeout: 5000 }).toBe(true);
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  expect((await playerView(page)).blanked).toEqual([]);
  expect(isGrey(await seen(page, echo.x, echo.y))).toBe(false);
});

test("a terminal's echo of a typed secret that scrolled is grey where the agent's screen had it, in the player and the video @app", async ({ page }) => {
  test.setTimeout(180_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const opened = await openWithSecret(page, desktop, 'scrolled');
  const h = opened.handle;
  [handle, secret] = [h, opened.ref];
  const { id, ref } = opened;
  // A `read -r` on the xterm's last line, which echoes what is typed there from its first column.
  // In the command line that fills the screen: the testenv's bash has no readline, so a `read -r`
  // typed in an act of its own before `clear` ran had its echo cleared, and the secret's echo then
  // followed the prompt, outside the field.
  await act(page, h, [
    { type: 'key', keys: 'ctrl+u' },
    { type: 'type', text: 'clear; seq -f fill-%g 40; read -r P\n' },
  ]);
  await page.waitForTimeout(1000);
  expect((await devMcp(page, 'observe', { handle: h })).isError).toBe(false);
  const v = desktop.vnc;
  const [c0, c1, last] = [xtermCell(v, 0, 29), xtermCell(v, 1, 29), xtermCell(v, 0, 28)];
  const [cw, ch] = [c1.x - c0.x, c0.y - last.y];
  const region = { x: Math.round(c0.x - cw / 2), y: Math.round(c0.y - ch / 2), width: Math.round(40 * cw), height: Math.round(ch) };
  await typeSecret(page, h, ref, region);
  await page.waitForTimeout(1500);
  // Return ends the read, and three more lines and a prompt scroll the echo up five lines.
  await act(page, h, [
    { type: 'key', keys: 'Return' },
    { type: 'type', text: 'seq -f more-%g 3\n' },
  ]);
  await page.waitForTimeout(1500);
  expect((await devMcp(page, 'observe', { handle: h })).isError).toBe(false);
  await page.waitForTimeout(1500);
  expect((await devMcp(page, 'session_close', { handle: h })).isError).toBe(false);
  handle = undefined;
  await recordingState(page, id, 'complete');

  // The echo's second character, five lines up; and the field's old place, the new prompt's.
  const [echo, old] = [xtermCell(v, 1, 24), xtermCell(v, 1, 29)];
  const screens = await events(page, id, 'secret_blanks');
  const scrolled = screens.at(-1);
  const inks = (scrolled?.v['inks'] ?? []) as { x: number; y: number; width: number; height: number }[];
  expect(inks.some((i) => inside(i, echo)), JSON.stringify(screens)).toBe(true);
  const greyed = [...(scrolled!.v['fields'] as never[]), ...(scrolled!.v['inks'] as never[])];
  expect(greyed.some((r) => inside(r, old))).toBe(false);

  // The player, at the screen's mark (after the screen's last change) and at the end.
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  for (const ms of [Math.ceil(scrolled!.t_us / 1000), (await playerView(page)).duration_ms]) {
    await seekTo(page, ms);
    expect((await playerView(page)).blanked, `at ${ms} ms`).toEqual(greyed);
    await expect.poll(async () => isGrey(await seen(page, echo.x, echo.y)), { timeout: 5000 }).toBe(true);
    expect(isGrey(await seen(page, old.x, old.y)), `the new prompt at ${ms} ms`).toBe(false);
  }

  // The Video tab, at the first picture after the mark: the echo grey there, the prompt not.
  const surface = (await playerHook(page).desktopStats()) as { surface: [number, number] | null };
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });
  // Read once the seek's picture is presented: at `seeked` Chromium may have none to draw yet, and
  // the canvas reads 0,0,0 everywhere (5 of 114 runs of this test on 4 workers).
  const at = Math.ceil(scrolled!.t_us / 500_000) * 0.5 + 0.25;
  const [echoRgb, oldRgb] = await page.getByTestId('app-video-element').evaluate(
    (e, { at, points, width }) =>
      new Promise<number[][]>((done) => {
        const video = e as HTMLVideoElement;
        const presented: VideoFrameRequestCallback = () => {
          if (video.seeking) {
            video.requestVideoFrameCallback(presented);
            return;
          }
          const c = document.createElement('canvas');
          [c.width, c.height] = [video.videoWidth, video.videoHeight];
          const g = c.getContext('2d', { willReadFrequently: true })!;
          g.drawImage(video, 0, 0);
          const k = video.videoWidth / width;
          done(points.map((p) => [...g.getImageData(Math.floor(p.x * k), Math.floor(p.y * k), 1, 1).data.subarray(0, 3)]));
        };
        video.requestVideoFrameCallback(presented);
        video.currentTime = at;
      }),
    { at, points: [echo, old], width: surface.surface![0] },
  );
  expect(echoRgb!.every((c, i) => Math.abs(c - GREY[i]!) <= 16), String(echoRgb)).toBe(true);
  expect(isGrey(oldRgb!), String(oldRgb)).toBe(false);
});

// The same flow with no screen taken after the scroll.
// `salsa frame` finds the echo again as the picture changes, and the recording marks where it went
// within a moment of the move; the player and the Video tab grey it there from the mark, and the
// seek bar's thumbnail (a display checkpoint, greyed as it was taken) shows it grey.
test("a typed secret's echo that scrolls with no screen after it is grey where it went, in the player, the video and the thumbnail @app", async ({
  page,
}) => {
  test.setTimeout(180_000);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const opened = await openWithSecret(page, desktop, 'between');
  const h = opened.handle;
  [handle, secret] = [h, opened.ref];
  const { id, ref } = opened;
  await act(page, h, [
    { type: 'key', keys: 'ctrl+u' },
    { type: 'type', text: 'clear; seq -f fill-%g 40; read -r P\n' },
  ]);
  await page.waitForTimeout(1000);
  expect((await devMcp(page, 'observe', { handle: h })).isError).toBe(false);
  const v = desktop.vnc;
  const [c0, c1, last] = [xtermCell(v, 0, 29), xtermCell(v, 1, 29), xtermCell(v, 0, 28)];
  const [cw, ch] = [c1.x - c0.x, c0.y - last.y];
  const region = { x: Math.round(c0.x - cw / 2), y: Math.round(c0.y - ch / 2), width: Math.round(40 * cw), height: Math.round(ch) };
  await typeSecret(page, h, ref, region);
  await page.waitForTimeout(1500);
  // Return ends the read, and three more lines and a prompt scroll the echo up five lines; no
  // screen is taken after it. Held past a checkpoint's 5 s, so that one is taken of it.
  await act(page, h, [
    { type: 'key', keys: 'Return' },
    { type: 'type', text: 'seq -f more-%g 3\n' },
  ]);
  await page.waitForTimeout(6500);
  expect((await devMcp(page, 'session_close', { handle: h })).isError).toBe(false);
  handle = undefined;
  await recordingState(page, id, 'complete');

  // The echo's second character, five lines up.
  const echo = xtermCell(v, 1, 24);
  const marks = await events(page, id, 'secret_blanks');
  const moved = marks.find((m) => ((m.v['inks'] ?? []) as { x: number; y: number; width: number; height: number }[]).some((i) => inside(i, echo)));
  expect(moved, JSON.stringify(marks)).toBeDefined();
  const greyed = [...(moved!.v['fields'] as never[]), ...(moved!.v['inks'] as never[])];

  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const callAt = async (text: string) => Number(await page.getByTestId('app-recording-call').filter({ hasText: text }).getAttribute('data-t-ms'));
  // Marked within a moment of the scroll's act, not at a later screen (there is none).
  const scrolledAt = await callAt('#6 act');
  expect(moved!.t_us / 1000 - scrolledAt).toBeLessThan(1500);
  // The player, at the mark and at the end.
  const duration = (await playerView(page)).duration_ms;
  for (const ms of [Math.ceil(moved!.t_us / 1000), duration]) {
    await seekTo(page, ms);
    expect((await playerView(page)).blanked, `at ${ms} ms`).toEqual(greyed);
    await expect.poll(async () => isGrey(await seen(page, echo.x, echo.y)), { timeout: 5000 }).toBe(true);
  }

  // The seek bar's thumbnail at the end: the newest checkpoint, taken after the scroll, the echo
  // grey in it.
  const bar = page.getByTestId('app-player-seek');
  const box = (await bar.boundingBox())!;
  await page.mouse.move(box.x + box.width - 1, box.y + box.height / 2);
  const picture = page.getByTestId('app-player-thumb-picture');
  await expect(picture).toBeVisible();
  await expect(picture).toHaveAttribute('data-t-ms', /^\d+$/);
  expect(Number(await picture.getAttribute('data-t-ms'))).toBeGreaterThan(moved!.t_us / 1000);
  const surface = (await playerHook(page).desktopStats()) as { surface: [number, number] | null };
  const thumbRgb = await picture.evaluate(
    (c: HTMLCanvasElement, { p, width }) => {
      const k = c.width / width;
      return [...c.getContext('2d')!.getImageData(Math.floor(p.x * k), Math.floor(p.y * k), 1, 1).data.subarray(0, 3)];
    },
    { p: echo, width: surface.surface![0] },
  );
  expect(thumbRgb.every((c, i) => Math.abs(c - GREY[i]!) <= 16), String(thumbRgb)).toBe(true);
  await page.mouse.move(box.x + box.width / 2, box.y - 200);

  // The Video tab, at the first picture after the mark: the echo grey there.
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });
  const at = Math.ceil(moved!.t_us / 500_000) * 0.5 + 0.25;
  const echoRgb = await page.getByTestId('app-video-element').evaluate(
    (e, { at, p, width }) =>
      new Promise<number[]>((done) => {
        const video = e as HTMLVideoElement;
        const presented: VideoFrameRequestCallback = () => {
          if (video.seeking) {
            video.requestVideoFrameCallback(presented);
            return;
          }
          const c = document.createElement('canvas');
          [c.width, c.height] = [video.videoWidth, video.videoHeight];
          const g = c.getContext('2d', { willReadFrequently: true })!;
          g.drawImage(video, 0, 0);
          const k = video.videoWidth / width;
          done([...g.getImageData(Math.floor(p.x * k), Math.floor(p.y * k), 1, 1).data.subarray(0, 3)]);
        };
        video.requestVideoFrameCallback(presented);
        video.currentTime = at;
      }),
    { at, p: echo, width: surface.surface![0] },
  );
  expect(echoRgb.every((c, i) => Math.abs(c - GREY[i]!) <= 16), String(echoRgb)).toBe(true);
});
