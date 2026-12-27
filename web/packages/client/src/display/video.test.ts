import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Screen, Still, StillReason, VideoConfig, VideoFrame } from '../swp/index.ts';
import { COLOR_SPACE, LATE_FOR_MS, LATE_MS, Lateness, VideoError, VideoRules, codedBox, colorSpaceOf, drawGeometry, stillGeometry } from './video.ts';

function config(width = 64, height = 48, picture_width = width, picture_height = height): VideoConfig {
  return { type: 'VideoConfig', codec: 'avc1.42c01f', width, height, picture_width, picture_height };
}

function frame(n: number, key: boolean, refine = false): VideoFrame {
  return { type: 'VideoFrame', frame: n, key, refine, data: Uint8Array.of(0, 0, 0, 1, n) };
}

function still(reason: StillReason = 'join', width = 32, height = 24, surface_width = 64, surface_height = 48): Still {
  return {
    type: 'Still',
    source: 9,
    width,
    height,
    surface_width,
    surface_height,
    reason,
    data: Uint8Array.of(0xff, 0xd8, 0xff, 0xd9),
  };
}

function rule(f: () => unknown): number {
  try {
    f();
  } catch (e) {
    if (e instanceof VideoError) return e.rule;
    throw e;
  }
  return 0;
}

test('a V stream must start with a VideoConfig', () => {
  const r = new VideoRules();
  assert.equal(rule(() => r.apply(frame(1, true))), 1);
  r.begin();
  assert.equal(r.apply(config()).type, 'config');
  assert.equal(r.apply(frame(1, true)).type, 'frame');
  // A new attachment starts over.
  r.begin();
  assert.equal(rule(() => r.apply(frame(2, true))), 1);
});

test('the first frame after a VideoConfig must be a key frame', () => {
  const r = new VideoRules();
  r.apply(config());
  assert.equal(rule(() => r.apply(frame(1, false))), 2);
  const r2 = new VideoRules();
  r2.apply(config());
  r2.apply(frame(1, true));
  assert.deepEqual(r2.apply(frame(2, false, true)), { type: 'frame', frame: 2, key: false, refine: true, data: Uint8Array.of(0, 0, 0, 1, 2) });
  // Each VideoConfig starts a stream again.
  r2.apply(config(32, 16));
  assert.equal(rule(() => r2.apply(frame(3, false))), 2);
  const r3 = new VideoRules();
  r3.apply(config());
  r3.apply(frame(1, true));
  r3.apply(config(32, 16));
  assert.equal(r3.apply(frame(2, true)).type, 'frame');
});

test('video frame numbers must increase', () => {
  const r = new VideoRules();
  r.apply(config());
  r.apply(frame(5, true));
  assert.equal(rule(() => r.apply(frame(5, false))), 3);
  const r2 = new VideoRules();
  r2.apply(config());
  r2.apply(frame(5, true));
  assert.equal(rule(() => r2.apply(frame(4, false))), 3);
  // Across configs too: frames count per session.
  const r3 = new VideoRules();
  r3.apply(config());
  r3.apply(frame(7, true));
  r3.apply(config(32, 16));
  assert.equal(rule(() => r3.apply(frame(7, true))), 3);
  assert.equal(r3.apply(frame(8, true)).type, 'frame');
});

test('a frame stream\'s droppable frame is decoded right after the frame it follows, or dropped', () => {
  const droppable = (n: number, after: number): VideoFrame => ({ ...frame(n, false), after });
  const r = new VideoRules();
  r.apply(config());
  // Before the key frame: nothing for it to follow.
  assert.equal(r.apply(droppable(1, 1)).type, 'drop');
  r.apply(frame(2, true));
  // In its place: decoded, and the stream goes on from it.
  assert.equal(r.apply(droppable(3, 2)).type, 'frame');
  assert.equal(r.apply(frame(4, false)).type, 'frame');
  // Late, after a newer frame on channel 17's stream: dropped, not a rule broken.
  assert.equal(r.apply(droppable(5, 4)).type, 'frame');
  assert.equal(r.apply(frame(6, false)).type, 'frame');
  assert.equal(r.apply(droppable(5, 4)).type, 'drop');
  assert.equal(r.apply(frame(7, false)).type, 'frame');
  // Early, before the frame it follows: dropped, and that frame is still decoded after it.
  assert.equal(r.apply(droppable(9, 8)).type, 'drop');
  assert.equal(r.apply(frame(8, false)).type, 'frame');
  // After a still, or once a new VideoConfig waits for its key frame: dropped.
  r.apply(still('behind'));
  assert.equal(r.apply(droppable(9, 8)).type, 'drop');
  r.apply(config());
  assert.equal(r.apply(droppable(9, 8)).type, 'drop');
  assert.equal(r.apply(frame(10, true)).type, 'frame');
  // A frame that doesn't come after the one it names is never decoded.
  assert.equal(r.apply(droppable(10, 10)).type, 'drop');
});

test('a scaled picture is drawn over the whole surface', () => {
  // A 4096 × 2160 desktop sent as 2048 × 1080: the decoded picture fills the 4096 × 2160 canvas.
  assert.deepEqual(drawGeometry(config(4096, 2160, 2048, 1080)), {
    width: 4096,
    height: 2160,
    pictureWidth: 2048,
    pictureHeight: 1080,
    codedWidth: 2048,
    codedHeight: 1080,
  });
  // An unscaled one is drawn as it is; odd sides are coded even, and only the picture is drawn.
  assert.deepEqual(drawGeometry(config(1023, 767)), {
    width: 1023,
    height: 767,
    pictureWidth: 1023,
    pictureHeight: 767,
    codedWidth: 1024,
    codedHeight: 768,
  });
  const r = new VideoRules();
  const step = r.apply(config(8192, 8192, 2048, 2048));
  assert.equal(step.type, 'config');
  if (step.type === 'config') assert.equal(step.geometry.width / step.geometry.pictureWidth, 4);
});

test('a closed stream drops its frames until the next VideoConfig', () => {
  // A V frame sent before the Epoch that returns the slot to passthrough, arriving after it over
  // WebTransport: dropped, not a broken rule.
  const r = new VideoRules();
  r.apply(config());
  r.apply(frame(1, true));
  r.apply(frame(2, false));
  r.close();
  assert.deepEqual(r.apply(frame(3, false)), { type: 'drop' });
  assert.deepEqual(r.apply(frame(4, true)), { type: 'drop' });
  // A VideoConfig starts it again, with the rules as before: a key frame first, numbers increasing.
  assert.equal(r.apply(config()).type, 'config');
  assert.equal(rule(() => r.apply(frame(5, false))), 2);
  const r2 = new VideoRules();
  r2.apply(config());
  r2.apply(frame(6, true));
  r2.close();
  r2.apply(frame(7, false));
  r2.apply(config());
  assert.equal(rule(() => r2.apply(frame(6, true))), 3);
  assert.equal(r2.apply(frame(8, true)).type, 'frame');
  // A new attachment opens it: its first message must be a VideoConfig again.
  const r3 = new VideoRules();
  r3.close();
  r3.begin();
  assert.equal(rule(() => r3.apply(frame(1, true))), 1);
});

test('a still may come first, and a still ends the video stream until the next VideoConfig', () => {
  // Rule 1: a joiner's first message is its masking still.
  const r = new VideoRules();
  r.begin();
  assert.equal(r.apply(still()).type, 'still');
  // Rule 5: no frame after it until a VideoConfig.
  assert.equal(rule(() => r.apply(frame(3, true))), 5);
  const r2 = new VideoRules();
  r2.apply(still());
  assert.equal(r2.apply(config()).type, 'config');
  assert.equal(r2.apply(frame(3, true)).type, 'frame');
  assert.equal(r2.apply(frame(5, false)).type, 'frame');
  // A rejoin (behind): a still ends the stream again; frame numbers still increase across it.
  assert.equal(r2.apply(still('behind')).type, 'still');
  assert.equal(rule(() => r2.apply(frame(6, false))), 5);
  r2.apply(config());
  assert.equal(rule(() => r2.apply(frame(5, true))), 3);
  assert.equal(r2.apply(frame(9, true)).type, 'frame');
  // The page's return from away: the stream is closed, and the masking still is drawn.
  r2.close();
  assert.equal(r2.apply(still()).type, 'still');
  assert.equal(r2.apply(frame(10, false)).type, 'drop');
  r2.apply(config());
  assert.equal(r2.apply(frame(11, true)).type, 'frame');
  // After a display Epoch the canvas is the epoch's: stills are dropped until a VideoConfig.
  r2.close(true);
  assert.deepEqual(r2.apply(still()), { type: 'drop' });
  r2.close();
  assert.deepEqual(r2.apply(still()), { type: 'drop' });
  assert.equal(r2.apply(config()).type, 'config');
  assert.equal(r2.apply(still()).type, 'still');
  // Without a still, rule 1 holds as before.
  const r3 = new VideoRules();
  assert.equal(rule(() => r3.apply(frame(1, true))), 1);
});

test('a Screen is drawn ahead of the first VideoConfig, or between one of its size and its stream\'s first frame, and dropped anywhere else', () => {
  const screen = (width = 64, height = 48): Screen => ({ type: 'Screen', width, height, tiles: [[0, 0, width, height, 1]], data: Uint8Array.of(7) });
  const rules = new VideoRules();
  rules.begin();
  // Ahead of any VideoConfig it says its surface itself, and is no frame: one still can't
  // come before a config.
  assert.equal(rules.apply(screen(32, 48)).type, 'screen');
  assert.equal(rule(() => rules.apply(frame(1, true))), 1);
  rules.begin();
  rules.apply(config());
  // Of another surface than the stream's.
  assert.equal(rules.apply(screen(32, 48)).type, 'drop');
  const step = rules.apply(screen());
  assert.equal(step.type, 'screen');
  assert.deepEqual(step.type === 'screen' && step.screen, screen());
  // The key frame is still the stream's first: a Screen is no frame of it.
  assert.equal(rule(() => rules.apply(frame(1, false))), 2);
  assert.equal(rules.apply(frame(1, true)).type, 'frame');
  // Over the stream's own picture it would draw an older one.
  assert.equal(rules.apply(screen()).type, 'drop');
  // After a still, and on a closed stream: dropped until the next VideoConfig.
  rules.apply(still());
  assert.equal(rules.apply(screen()).type, 'drop');
  rules.apply(config());
  rules.close();
  assert.equal(rules.apply(screen()).type, 'drop');
  rules.apply(config());
  assert.equal(rules.apply(screen()).type, 'screen');
  // A stills attachment takes stills alone.
  rules.begin(true);
  assert.equal(rule(() => rules.apply(screen())), 6);
});

test('a stills attachment refuses video', () => {
  const r = new VideoRules();
  r.begin(true);
  assert.equal(r.apply(still('stills')).type, 'still');
  assert.equal(r.apply(still('stills')).type, 'still');
  assert.equal(rule(() => r.apply(config())), 6);
  const r2 = new VideoRules();
  r2.begin(true);
  assert.equal(rule(() => r2.apply(frame(1, true))), 6);
  // Even closed, video breaks rule 6; a new V attachment takes video again.
  r2.close();
  assert.equal(rule(() => r2.apply(frame(2, true))), 6);
  r2.begin();
  assert.equal(r2.apply(config()).type, 'config');
});

test('a still is drawn over the whole surface', () => {
  // A 2560 × 1440 desktop's 1280 × 720 still fills the 2560 × 1440 canvas.
  assert.deepEqual(stillGeometry(still('join', 1280, 720, 2560, 1440)), {
    width: 2560,
    height: 1440,
    imageWidth: 1280,
    imageHeight: 720,
  });
  // An 800 × 600 desktop's still is its own size.
  assert.deepEqual(stillGeometry(still('stills', 800, 600, 800, 600)), {
    width: 800,
    height: 600,
    imageWidth: 800,
    imageHeight: 600,
  });
  const r = new VideoRules();
  const step = r.apply(still('budget', 960, 720, 1024, 768));
  assert.equal(step.type, 'still');
  if (step.type === 'still') {
    assert.equal(step.geometry.width, 1024);
    assert.equal(step.geometry.imageWidth, 960);
    assert.equal(step.still.reason, 'budget');
  }
});

test('a bt601-limited stream is decoded as SMPTE 170M at limited range', () => {
  // The GPU broker's colour, as NVENC converts RGB.
  assert.deepEqual(colorSpaceOf('bt601-limited'), {
    primaries: 'bt709',
    transfer: 'iec61966-2-1',
    matrix: 'smpte170m',
    fullRange: false,
  });
});

test('a stream without a color is decoded as BT.709 at full range', () => {
  const expected = { primaries: 'bt709', transfer: 'iec61966-2-1', matrix: 'bt709', fullRange: true };
  assert.deepEqual(COLOR_SPACE, expected);
  assert.deepEqual(colorSpaceOf(undefined), expected);
  assert.deepEqual(colorSpaceOf('bt709-full'), expected);
  // A config as the decoder hands it over: no color field means bt709-full.
  assert.equal(config().color, undefined);
  assert.deepEqual(colorSpaceOf(config().color), expected);
});

test("a frame's rects are drawn from their box, even-sided, where it is a part of the picture", () => {
  // A 480 × 360 video in a window on a 1280 × 800 desktop: the box is the window.
  assert.deepEqual(codedBox([[400, 220, 480, 360]], 1280, 800), [400, 220, 480, 360]);
  // Odd edges go out to the even ones around them (a chroma sample is two pixels each way).
  assert.deepEqual(codedBox([[401, 221, 478, 357]], 1280, 800), [400, 220, 480, 358]);
  // Several rects have one box.
  assert.deepEqual(codedBox([[16, 32, 64, 16], [48, 64, 160, 32]], 1280, 800), [16, 32, 192, 64]);
  // A rect over the picture's edge is cut at it, at an odd edge too.
  assert.deepEqual(codedBox([[1000, 700, 400, 200]], 1279, 799), [1000, 700, 279, 99]);
  // Over half the picture, or nothing of it: the frame is drawn from as it is.
  assert.equal(codedBox([[0, 0, 1280, 401]], 1280, 800), null);
  assert.equal(codedBox([[0, 0, 16, 16], [1264, 784, 16, 16]], 1280, 800), null);
  assert.equal(codedBox([[1280, 0, 16, 16]], 1280, 800), null);
  assert.equal(codedBox([], 1280, 800), null);
});

test('frames shown late for a while are told, and again while it lasts; a stall is not', () => {
  const l = new Lateness();
  // Shown as they come, a few ms after each arrives: nothing to tell.
  for (let t = 0; t < 1000; t += 33) assert.equal(l.shown(t, t + 4), null);
  // A decoder that falls behind: each frame later than the one before. Told once it has lasted
  // LATE_FOR_MS, with how late that frame was, then again each LATE_FOR_MS.
  const told: [number, number][] = [];
  for (let n = 0; n < 20; n++) {
    const [arrived, shown] = [2000 + n * 33, 2000 + n * 33 + LATE_MS + n * 10];
    const ms = l.shown(arrived, shown);
    if (ms !== null) told.push([n, ms]);
  }
  assert.deepEqual(told, [[5, 100], [10, 150], [15, 200]]);
  // On time again, then a stall of 150 ms: the frames that queued are shown at once after it,
  // late, and the next ones on time. Nothing is told.
  assert.equal(l.shown(3000, 3004), null);
  for (const arrived of [3033, 3066, 3100, 3133]) assert.equal(l.shown(arrived, 3190), null);
  assert.equal(l.shown(3166, 3192), null);
  for (let t = 3200; t < 3600; t += 33) assert.equal(l.shown(t, t + 4), null);
  // A new stream starts the count again, and the most it says is 10 s.
  assert.equal(l.shown(4000, 4100), null);
  l.reset();
  assert.equal(l.shown(4033, 4150), null);
  assert.equal(l.shown(4066, 4150 + LATE_FOR_MS - 1), null);
  assert.equal(l.shown(4100, 4150 + LATE_FOR_MS), 250);
  assert.equal(l.shown(5000, 60_000), 10_000);
});
