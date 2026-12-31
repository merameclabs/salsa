// A desktop recording's video, the MP4 the server makes from its records in a sandbox
// (`salsa replay`), on the `--dev` server. Its page plays it in the Video tab beside the forensic
// replay; the browser's own player seeks it by ranges; each playback from its first byte is
// audited, a video the server couldn't make says why, and a terminal recording has no video. Each
// start of the player is a playback its requests name, so a live recording's ranges come from one
// video (the edge's `a_live_recordings_playback_is_served_from_one_video` holds
// the rest), and a player that fails while the video is there starts again by itself.

import { type Page, type Request, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { agentRecording, recordTerminal, recordingState } from './app-recordings-helpers.ts';
import { type Desktop, desktopFor, env, rest } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let desktop: Desktop | undefined;
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

const SAME_ORIGIN = { 'Sec-Fetch-Site': 'same-origin' };

/** The video's picture now, drawn small: a digest of its pixels. */
function picture(page: Page): Promise<string> {
  return page.getByTestId('app-video-element').evaluate((e) => {
    const v = e as HTMLVideoElement;
    const c = document.createElement('canvas');
    c.width = 64;
    c.height = 48;
    const g = c.getContext('2d', { willReadFrequently: true })!;
    g.drawImage(v, 0, 0, 64, 48);
    const d = g.getImageData(0, 0, 64, 48).data;
    let h = 0;
    for (let i = 0; i < d.length; i += 4) h = (Math.imul(h, 31) + (d[i]! >> 4) * 256 + (d[i + 1]! >> 4) * 16 + (d[i + 2]! >> 4)) | 0;
    return String(h);
  });
}

/** Seeks the video to `s` seconds and waits for the picture there. */
async function seek(page: Page, s: number): Promise<void> {
  await page.getByTestId('app-video-element').evaluate(
    (e, at) =>
      new Promise<void>((done) => {
        const v = e as HTMLVideoElement;
        v.addEventListener('seeked', () => done(), { once: true });
        v.currentTime = at;
      }),
    s,
  );
}

/** The `playback` each request for `id`'s video names as the page makes them, until `stop`. */
function playbacks(page: Page, id: string): { names: string[]; stop: () => void } {
  const names: string[] = [];
  const seen = (r: Request) => {
    const url = new URL(r.url());
    if (url.pathname === `/api/v1/recordings/${id}/video`) names.push(url.searchParams.get('playback') ?? '');
  };
  page.on('request', seen);
  return { names, stop: () => page.off('request', seen) };
}

/** How many `recording.played` entries of format `mp4` the audit log holds for `id`. */
async function playedMp4(page: Page, id: string): Promise<number> {
  const got = await page.request.get(`${salsaUrl()}/api/v1/audit?action=recording.played&subject=${id}&limit=200`, { headers: SAME_ORIGIN });
  expect(got.status()).toBe(200);
  const items = ((await got.json()) as { items: { detail: { format?: string } }[] }).items;
  return items.filter((i) => i.detail.format === 'mp4').length;
}

test("a desktop recording's video plays in its Video tab, seeks at once, and each playback is audited @app", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  // The dev agent types one line, waits, types another, and closes the desktop.
  const opened = await rest(page, 'POST', '/sessions', { target: desktop.target, open_key: `video73-${Date.now()}` });
  expect(opened.status).toBe(201);
  const handle = opened.body.handle as string;
  const id = agentRecording(handle);
  expect((await rest(page, 'POST', `/sessions/${handle}/observe`, {})).status).toBe(200);
  const act = async (text: string) => {
    const acted = await rest(page, 'POST', `/sessions/${handle}/act`, {
      space: 'screen',
      actions: [
        { type: 'click', x: 200, y: 100 },
        { type: 'type', text: `echo ${text}\n` },
      ],
    });
    expect(acted.status).toBe(200);
  };
  await act('first-line');
  // Three seconds apart: pictures half a second apart show the first line alone between them.
  await page.waitForTimeout(3000);
  await act('second-line');
  await page.waitForTimeout(1500);

  // While it is live, its Video tab plays what is recorded so far, and every request the player
  // makes names its one playback.
  const live = playbacks(page, id);
  await page.goto(appUrl(`recordings/${id}`));
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });
  const livePlayback = await page.getByTestId('app-video-element').getAttribute('data-playback');
  expect(livePlayback).toMatch(/^[A-Za-z0-9_-]{1,64}$/);
  live.stop();
  expect(live.names.length).toBeGreaterThan(0);
  expect(new Set(live.names)).toEqual(new Set([livePlayback]));

  expect((await rest(page, 'DELETE', `/sessions/${handle}`)).status).toBe(204);
  await recordingState(page, id, 'complete');
  const got = await rest(page, 'GET', `/recordings/${id}`);
  const durationMs = got.body.duration_ms as number;

  // The dev user plays their own recording: the forensic replay is the first tab.
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-recording-view-forensic')).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  const before = await playedMp4(page, id);

  // The Video tab: made, then Ready, as long as the recording, and seekable to its end; a new
  // playback, which its seeks all name.
  const named = playbacks(page, id);
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-recording-view-video')).toHaveAttribute('aria-selected', 'true');
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 60_000 });
  const shape = await page.getByTestId('app-video-element').evaluate((e) => {
    const v = e as HTMLVideoElement;
    return { duration: v.duration, seekable: v.seekable.length > 0 ? v.seekable.end(0) : 0, width: v.videoWidth, height: v.videoHeight };
  });
  expect(Math.abs(shape.duration * 1000 - durationMs)).toBeLessThan(600);
  expect(shape.seekable).toBeCloseTo(shape.duration, 1);
  expect(shape.width).toBeGreaterThan(0);
  expect(shape.height).toBeGreaterThan(0);
  await expect.poll(() => playedMp4(page, id)).toBe(before + 1);

  // A seek shows the picture of its time: the end differs from the start, and seeking back to the
  // start shows it again.
  await seek(page, 0.6);
  const start = await picture(page);
  await seek(page, shape.duration - 0.1);
  const end = await picture(page);
  expect(end).not.toBe(start);
  await seek(page, 0.6);
  expect(await picture(page)).toBe(start);
  // The seeks read ranges, which aren't playbacks of their own.
  expect(await playedMp4(page, id)).toBe(before + 1);
  const playback = await page.getByTestId('app-video-element').getAttribute('data-playback');
  expect(playback).not.toBe(livePlayback);
  named.stop();
  expect(new Set(named.names)).toEqual(new Set([playback]));

  // A range is 206, from the kept video (no second replay), and its first box is ftyp.
  const range = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/video`, { headers: { ...SAME_ORIGIN, Range: 'bytes=0-15' } });
  expect(range.status()).toBe(206);
  expect(range.headers()['content-type']).toBe('video/mp4');
  const head = await range.body();
  expect(head.length).toBe(16);
  expect(head.subarray(4, 8).toString('latin1')).toBe('ftyp');

  // Back to the forensic replay: it plays as before.
  await page.getByTestId('app-recording-view-forensic').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });

  // A video the server couldn't make (its replay failed: 500 `internal`) says so with the server's
  // reason, not that the recording fails verification. The answer is the edge's,
  // stood in for: a real replay fails only when something is broken.
  const video = `**/api/v1/recordings/${id}/video?*`;
  const reason = "its video couldn't be made: salsa replay ended with code 1; the server's log says more";
  const unmade = {
    status: 500,
    contentType: 'application/problem+json',
    body: JSON.stringify({ type: 'about:blank', title: 'Internal Server Error', status: 500, detail: reason, code: 'internal', retryable: true, errors: null }),
  };
  await page.route(video, (route) => route.fulfill(unmade));
  await page.reload();
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Can’t play', { timeout: 15_000 });
  await expect(page.getByTestId('app-video-error')).toHaveText(`The server couldn’t make the video (${reason}). Try again, or use the exact replay.`);
  // Try again, once the server can: a new playback, Ready, and the focus stays on the player.
  const failedPlayback = await page.getByTestId('app-video-element').getAttribute('data-playback');
  await page.unroute(video);
  await page.getByTestId('app-video-again').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 15_000 });
  await expect(page.getByTestId('app-video-error')).toHaveCount(0);
  await expect(page.getByTestId('app-video-element')).toBeFocused();
  expect(await page.getByTestId('app-video-element').getAttribute('data-playback')).not.toBe(failedPlayback);

  // A server that fails the player's request once and makes the video the next time (a replay
  // ended part-way): the page asks again, finds the video, and the player starts
  // again by itself as a new playback, with no error, rather than blaming the browser.
  const first: string[] = [];
  await page.route(
    video,
    (route) => {
      first.push(new URL(route.request().url()).searchParams.get('playback') ?? '');
      return route.fulfill(unmade);
    },
    { times: 1 },
  );
  await page.reload();
  await page.getByTestId('app-recording-view-video').click();
  await expect(page.getByTestId('app-video-state')).toHaveText('Ready', { timeout: 15_000 });
  await expect(page.getByTestId('app-video-error')).toHaveCount(0);
  expect(first).toHaveLength(1);
  expect(await page.getByTestId('app-video-element').getAttribute('data-playback')).not.toBe(first[0]);
});

test('a terminal recording has no video @app', async ({ page }) => {
  const { id } = await recordTerminal(page);
  const got = await page.request.get(`${salsaUrl()}/api/v1/recordings/${id}/video`, { headers: SAME_ORIGIN });
  expect(got.status()).toBe(400);
  expect(((await got.json()) as { code: string }).code).toBe('invalid_request');
  // Its page has no tabs: its one player.
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText(/Ready|Ended/, { timeout: 15_000 });
  await expect(page.getByTestId('app-recording-views')).toHaveCount(0);
});
