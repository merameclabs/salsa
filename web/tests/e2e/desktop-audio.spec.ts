import type { ChildProcess } from 'node:child_process';

import { type Page, expect, test } from '@playwright/test';

import { field, save } from './app-admin-helpers.ts';
import { appUrl, copiedJoinLink, focused, hookOf } from './app-helpers.ts';
import {
  choose,
  clickToPlay,
  closeSession,
  desktopAudio,
  desktopDrawn,
  desktopInput,
  desktopPoint,
  devStats,
  menuItems,
  muteChecked,
  openDesktop,
  pointersSent,
  savePreferences,
  showWords,
  soundShown,
  withPreferences,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, playTone, pointerAt, rdpDesktopFor, stopTone, xGet, xtermCell } from './desktop-helpers.ts';

// An RDP desktop's sound: each audio test starts its own rdp testenv with `--audio` (the
// patched shadow server, which plays its FIFO to the session's RDPSND) and plays a 1 kHz tone into
// it with `salsa-dev tone`. The page decodes it in the net worker and plays it through its
// worklet; headless Chromium has no speaker, so the worklet's own measure of what it plays
// (`freq_hz`) stands in for hearing. And the pointer: motion on datagrams over WebTransport, on
// the vnc testenv's xterm.
//
// In the app: the old status bar's `audio: …` is the element's
// public `details.sound` (`playing`, `muted`, `suspended`; `none` where the bar had no item); the
// toolbar's Mute is the Session menu's Mute checkbox; and the browser's Mute setting, which
// outlived the old page, is the person's Sound in new desktops.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;
let tone: ChildProcess | undefined;

test.afterEach(async () => {
  stopTone(tone);
  tone = undefined;
  await desktop?.done();
  desktop = undefined;
});

/** An rdp desktop with sound, opened in the app with the page's `query` (`?transport=wss`), with a
 * 1 kHz tone playing into it. Its server offers PCM alone (Opus on the wire); with `aac`, AAC as
 * well, one access unit a wave, as Windows Server 2025 sends it. */
async function playing(page: Page, query = '', aac = false) {
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'), [aac ? '--aac' : '--audio']);
  desktop = d;
  await openDesktop(page, d.target, undefined, query);
  await clickToPlay(page);
  tone = playTone(d.vnc, ['--hz', '1000', '--ms', '25000']);
  await expect.poll(async () => (await desktopAudio(page)).played_ms, { timeout: 10_000 }).toBeGreaterThan(1000);
  return d;
}

/** The tone's frequency, as the worklet measures it: within `slack` of 1 kHz. */
async function hearsTheTone(page: Page, slack = 20): Promise<void> {
  await expect
    .poll(async () => Math.abs((await desktopAudio(page)).freq_hz - 1000), { timeout: 5000 })
    .toBeLessThanOrEqual(slack);
}

test("an rdp desktop plays the target's sound over WebTransport datagrams", async ({ page }) => {
  test.setTimeout(60_000);
  await playing(page, '?transport=webtransport');
  const a = await desktopAudio(page);
  expect(a.asked).toBe(true);
  expect(a.transport).toBe('webtransport');
  expect(a.frames).toBeGreaterThan(0);
  expect(a.datagrams).toBe(a.frames);
  expect(a.lost).toBe(0);
  expect(a.state).toBe('playing');
  expect(a.gain).toBe(1);
  await hearsTheTone(page);
  await soundShown(page, 'playing');
  expect(await menuItems(page)).toContain('app-session-menu-mute');
  expect(await muteChecked(page)).toBe('false');
});

test("an rdp target whose sound is off plays none, whatever Mute says, and plays once the form turns it on", async ({ page }) => {
  // Guacamole's disable-audio. The host plays its sound to every client's
  // RDPSND; a session of a target whose sound is off joins none, so nothing reaches the page.
  test.setTimeout(90_000);
  // This page's own preferences: Sound in new desktops is Playing, Mute off.
  await withPreferences(page, {});
  const d = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--audio'], { flags: ['--audio', 'off'] });
  desktop = d;
  await openDesktop(page, d.target, undefined, '?transport=webtransport');
  await clickToPlay(page);
  // The adapter took no sound: no RDPSND channel, static or dynamic, so no sound in its stats.
  expect((await devStats(page))['audio']).toBeNull();
  // A 2 s tone played on the host to its end: `salsa-dev tone` writes each 20 ms when it is due,
  // and the host reads it as it plays, so by the tone's exit the host has played nearly all of it.
  const off = playTone(d.vnc, ['--hz', '1000', '--ms', '2000']);
  tone = off;
  expect(await new Promise((resolve) => off.once('exit', resolve))).toBe(0);
  const a = await desktopAudio(page);
  expect(a.frames).toBe(0);
  expect(a.played_ms).toBe(0);
  expect(a.state).toBe('none');
  await soundShown(page, 'none');
  // With no sound there is nothing to mute: the Session menu has no Mute.
  expect(await menuItems(page)).not.toContain('app-session-menu-mute');
  await closeSession(page);

  // The admin turns its Sound on in the target's form; the next session plays the host's tone.
  await page.goto(appUrl(`admin/targets/${d.target}`));
  await expect(field(page, 'audio')).toHaveValue('off');
  await field(page, 'audio').selectOption('on');
  await save(page, d.target);
  await openDesktop(page, d.target, undefined, '?transport=webtransport');
  await clickToPlay(page);
  tone = playTone(d.vnc, ['--hz', '1000', '--ms', '25000']);
  await expect.poll(async () => (await desktopAudio(page)).played_ms, { timeout: 10_000 }).toBeGreaterThan(1000);
  await hearsTheTone(page);
  await soundShown(page, 'playing');
  expect((await devStats(page))['audio']).not.toBeNull();
});

test('over WSS the sound comes on the main stream with a deeper buffer', async ({ page }) => {
  test.setTimeout(60_000);
  await playing(page, '?transport=wss');
  await expect.poll(async () => (await desktopAudio(page)).frames, { timeout: 5000 }).toBeGreaterThanOrEqual(50);
  const a = await desktopAudio(page);
  expect(a.transport).toBe('wss');
  expect(a.datagrams).toBe(0);
  expect(a.target_ms).toBeGreaterThanOrEqual(80);
  await hearsTheTone(page);
});

test("a host's AAC passes through to the page, which decodes and plays it", async ({ page }) => {
  test.setTimeout(60_000);
  await playing(page, '?transport=webtransport', true);
  await expect.poll(async () => (await desktopAudio(page)).aac, { timeout: 5000 }).toBeGreaterThanOrEqual(50);
  const a = await desktopAudio(page);
  // Every frame is the host's AAC: nothing was encoded on the way.
  expect(a.aac).toBe(a.frames);
  expect(a.lost).toBe(0);
  expect(a.state).toBe('playing');
  await hearsTheTone(page);
  // The adapter took the host's AAC and passed it through.
  const stats = (await devStats(page))['audio'];
  expect(stats?.['format']?.['tag']).toBe(0xa106);
  expect(stats?.['aac']).toBe(true);
  expect(stats?.['aac_frames']).toBeGreaterThan(0);
  await soundShown(page, 'playing');
});

test("a lost datagram is rebuilt from the next frame's red copy", async ({ page }) => {
  test.setTimeout(60_000);
  await playing(page, '?transport=webtransport');
  await hookOf(page).dropAudioDatagrams(4);
  await expect.poll(async () => (await desktopAudio(page)).recovered, { timeout: 10_000 }).toBeGreaterThanOrEqual(10);
  expect((await desktopAudio(page)).lost).toBe(0);
  await hearsTheTone(page);
  await hookOf(page).dropAudioDatagrams(0);
});

test("a sound that stops plays out its last frame, and leaves the buffer empty", async ({ page }) => {
  // The adapter flushes a stopped sound's partial last frame 100 ms after its last wave,
  // after the page's buffer has run dry. That frame used to wait in the buffer for the next sound,
  // which then counted the whole pause as jitter. Four stops at different points of the tone.
  test.setTimeout(120_000);
  const d = await playing(page, '?transport=webtransport');
  for (let i = 0; i < 4; i++) {
    if (i > 0) {
      const before = (await desktopAudio(page)).played_ms;
      tone = playTone(d.vnc, ['--hz', '1000', '--ms', '25000']);
      await expect
        .poll(async () => (await desktopAudio(page)).played_ms - before, { timeout: 10_000 })
        .toBeGreaterThan(1000);
    }
    await page.waitForTimeout(250 + 130 * i);
    stopTone(tone);
    tone = undefined;
    // The tail comes 100 ms after the last wave and plays 100 ms after that; stats come every 250 ms.
    await page.waitForTimeout(2500);
    const a = await desktopAudio(page);
    expect(a.depth_ms, `stop ${i + 1}: nothing waits in the buffer`).toBe(0);
    expect(a.freq_hz).toBe(0);
  }
});

test('Mute silences the sound and stays on after a reload', async ({ page }) => {
  test.setTimeout(90_000);
  // This page's own preferences: the `--dev` server's one user is every parallel test's.
  await withPreferences(page, {});
  await playing(page);
  await choose(page, 'mute');
  await expect(desktopInput(page)).toBeFocused();
  await soundShown(page, 'muted');
  const a = await desktopAudio(page);
  expect(a.gain).toBe(0);
  expect(a.state).toBe('muted');
  expect(await muteChecked(page)).toBe('true');
  // The setting outlives the page: in the app, it is the person's Sound in new desktops, which
  // the session's Mute doesn't change, so the person saves it.
  await savePreferences(page, { sound: 'muted' });
  await page.goBack();
  await page.reload();
  await desktopDrawn(page);
  await clickToPlay(page);
  await expect.poll(async () => (await desktopAudio(page)).state, { timeout: 10_000 }).toBe('muted');
  await soundShown(page, 'muted');
  expect(await muteChecked(page)).toBe('true');
  // And off again.
  await choose(page, 'mute');
  await soundShown(page, 'playing');
  expect((await desktopAudio(page)).gain).toBe(1);
});

test("a viewer's toolbar holds Mute alone, and a muted viewer can unmute", async ({ page, browser }) => {
  test.setTimeout(60_000);
  await playing(page);
  const link = await copiedJoinLink(page);
  // A viewer whose browser has Mute on: the sound reaches it, so its Mute must too. In
  // the app, the viewer's Sound in new desktops is Muted.
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1400, height: 1300 } });
  const viewer = await context.newPage();
  await withPreferences(viewer, { muted: true });
  try {
    await viewer.goto(link);
    await desktopDrawn(viewer);
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    // A click into the desktop starts a context the browser may hold.
    await clickToPlay(viewer);
    await expect.poll(async () => (await desktopAudio(viewer)).state, { timeout: 10_000 }).toBe('muted');
    expect(await muteChecked(viewer)).toBe('true');
    await soundShown(viewer, 'muted');
    // The keys stay the controller's: a viewer's Session menu holds Mute and the zoom (how it
    // sees and hears the session), the join link, and what every session's has, Details and
    // Close. (The app gives a viewer its Full screen and the chord's hint.)
    expect(await menuItems(viewer)).toEqual([
      'app-session-menu-mute',
      'app-session-menu-zoom-fit',
      'app-session-menu-zoom-100',
      'app-session-menu-copy-link',
      'app-session-details',
      'app-session-close',
    ]);
    await choose(viewer, 'mute');
    await soundShown(viewer, 'playing');
    expect((await desktopAudio(viewer)).gain).toBe(1);
    await expect(desktopInput(viewer)).toBeFocused();
    await hearsTheTone(viewer);
    // A viewer's escape chord still goes to the session's toolbar, not to Mute: in the
    // app, to its Full screen, with Close next.
    await viewer.keyboard.press('Control+Alt+Shift+Enter');
    expect(await focused(viewer)).toBe('app-session-fullscreen');
    // And the menu's Mute is unchecked (read last: opening the menu moves the focus).
    expect(await muteChecked(viewer)).toBe('false');
  } finally {
    await context.close();
  }
});

test("the page's playout delay reaches the adapter's confirms", async ({ page }) => {
  test.setTimeout(60_000);
  await playing(page);
  await expect
    .poll(
      async () => {
        const page_ms = (await desktopAudio(page)).delay_ms;
        const adapter_ms = (await devStats(page))['audio']?.['delay_ms'];
        return page_ms !== null && page_ms > 0 && adapter_ms === page_ms;
      },
      { timeout: 5000 },
    )
    .toBe(true);
});

test('a page that joins at load makes its sound there, and a click into the desktop starts it', async ({
  page,
  playwright,
  launchOptions,
}) => {
  test.setTimeout(60_000);
  await playing(page);
  const link = await copiedJoinLink(page);
  // A browser of its own, with the policy that wants a click: the worker's has played this
  // origin's sound in earlier tests, and Chromium's media engagement then lets a context start
  // with none. Even this one lets it now and then (1 run in 6 here), so the browser's choice isn't
  // asserted: the page's is, that it made its context at load.
  const fresh = await playwright.chromium.launch({
    ...launchOptions,
    args: [
      ...(launchOptions.args ?? []),
      '--autoplay-policy=document-user-activation-required',
      '--disable-features=MediaEngagementBypassAutoplayPolicies,PreloadMediaEngagementData',
    ],
  });
  const viewer = await fresh.newPage({ viewport: { width: 1400, height: 1300 }, ignoreHTTPSErrors: true });
  try {
    // No click. The context is made: suspended, or running and playing. With none, the state
    // reads `playing` and nothing plays.
    await viewer.goto(link);
    await desktopDrawn(viewer);
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    let seen = '';
    await expect
      .poll(
        async () => {
          const a = await desktopAudio(viewer);
          seen = JSON.stringify({ state: a.state, asked: a.asked, frames: a.frames, played_ms: a.played_ms });
          return a.state === 'suspended' || (a.state === 'playing' && a.played_ms > 500);
        },
        { timeout: 10_000 },
      )
      .toBe(true)
      .catch((e: unknown) => {
        throw new Error(`${String(e)}\nthe viewer's sound at the last try: ${seen}`);
      });
    expect((await desktopAudio(viewer)).asked).toBe(true);
    if ((await desktopAudio(viewer)).state === 'suspended') {
      // The browser holds it: the details say so, and nothing has played.
      await soundShown(viewer, 'suspended');
      expect((await desktopAudio(viewer)).played_ms).toBe(0);
      // A click into the desktop starts it.
      await clickToPlay(viewer);
      await expect.poll(async () => (await desktopAudio(viewer)).state, { timeout: 5000 }).toBe('playing');
      await expect.poll(async () => (await desktopAudio(viewer)).played_ms, { timeout: 5000 }).toBeGreaterThan(500);
    }
    await soundShown(viewer, 'playing');
    await hearsTheTone(viewer);
  } finally {
    await fresh.close();
  }
});

test('a vnc desktop shows no sound controls', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  // Long enough for a frame that would come.
  await page.waitForTimeout(1500);
  const a = await desktopAudio(page);
  expect(a.asked).toBe(true);
  expect(a.frames).toBe(0);
  expect(a.state).toBe('none');
  await soundShown(page, 'none');
  expect(await menuItems(page)).not.toContain('app-session-menu-mute');
});

test('pointer motion goes on datagrams over WebTransport, presses and releases on the stream', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, undefined, '?transport=webtransport');
  // The word alone at the start of row 0; then a pause, so that the drag's press isn't a second
  // click to xterm.
  await showWords(page, v, ['drag-me-please']);
  await page.waitForTimeout(400);
  // Drag across it, from its first letter to the cell after its last: xterm's selection ends
  // before the cell under the pointer.
  const from = xtermCell(v, 0, 0);
  const to = xtermCell(v, 14, 0);
  const a = await desktopPoint(page, from.x, from.y);
  const b = await desktopPoint(page, to.x, to.y);
  await page.mouse.move(a.x, a.y);
  await page.mouse.down();
  await page.mouse.move(b.x, b.y, { steps: 12 });
  await page.mouse.up();
  await expect.poll(() => xGet(v, 'primary'), { timeout: 5000 }).toBe('drag-me-please');
  // The X pointer ends at the release, within a pixel of the page's rounding.
  await expect
    .poll(
      () => {
        const at = pointerAt(v);
        return Math.abs(at.x - to.x) <= 1 && Math.abs(at.y - to.y) <= 1;
      },
      { timeout: 3000 },
    )
    .toBe(true);
  // The worker reports each send after it: wait for the release's report.
  await expect.poll(async () => (await pointersSent(page)).at(-1)?.buttons, { timeout: 3000 }).toBe(0);
  const sent = await pointersSent(page);
  expect(sent.map((p) => p.seq)).toEqual(sent.map((_, i) => i + 1));
  let held = 0;
  for (const p of sent) {
    const motion = p.wheel === null && p.buttons === held;
    expect(p.via, `seq ${p.seq}`).toBe(motion ? 'datagram' : 'stream');
    held = p.buttons;
  }
  // The drag's press and release, and motion between them with the button held.
  expect(sent.some((p) => p.buttons === 1 && p.via === 'stream')).toBe(true);
  expect(sent.some((p) => p.buttons === 1 && p.via === 'datagram')).toBe(true);
  expect(sent.at(-1)?.via).toBe('stream');
  expect(sent.at(-1)?.buttons).toBe(0);
});

test('over WSS every Pointer goes on the stream, numbered from 1', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, undefined, '?transport=wss');
  const target = xtermCell(v, 20, 5);
  const p = await desktopPoint(page, target.x, target.y);
  await page.mouse.move(p.x - 30, p.y - 20, { steps: 4 });
  await page.waitForTimeout(50);
  await page.mouse.click(p.x, p.y);
  // The click lands: the X pointer is where it pressed.
  await expect
    .poll(
      () => {
        const at = pointerAt(v);
        return Math.abs(at.x - target.x) <= 1 && Math.abs(at.y - target.y) <= 1;
      },
      { timeout: 3000 },
    )
    .toBe(true);
  // The X pointer gets there on the move before the press, and the worker reports each send
  // after it: wait for the release's report.
  await expect
    .poll(
      async () => {
        const sent = await pointersSent(page);
        return sent.some((s) => s.buttons === 1) && sent.at(-1)?.buttons === 0;
      },
      { timeout: 3000 },
    )
    .toBe(true);
  const sent = await pointersSent(page);
  // Motion, the press and the release.
  expect(sent.length).toBeGreaterThanOrEqual(3);
  expect(sent.map((s) => s.seq)).toEqual(sent.map((_, i) => i + 1));
  expect(sent.every((s) => s.via === 'stream')).toBe(true);
  expect(sent.some((s) => s.buttons === 1)).toBe(true);
});
