// The display worker (display-and-media.md §8.2–8.3):
// it draws a desktop onto the page's canvas, an OffscreenCanvas, from whichever stream comes.
//
// - **Rects** (channel 16): it decodes the display stream, enforces every display rule before it
//   draws (model.ts), and presents with one `putImageData` per completed `FrameEnd`: the frame's
//   changed area, or the whole surface at a new epoch's first.
// - **V** (channel 17): it enforces the video rules (video.ts), decodes each access unit with a
//   WebCodecs `VideoDecoder`, and draws each decoded frame at once: its picture over the whole
//   canvas. A `VideoConfig` probes the decoder (`prefer-hardware`, else `no-preference`) and
//   configures one; the messages that arrive meanwhile wait, in order.
//
// - **Passthrough** (channel 16): a layout epoch, which the layout model checks and the
//   WebGL2 compositor draws on the second canvas (`desktop-gl`), with the WASM codecs
//   (passthrough.ts); where WebGL is rendered in software the 2D compositor draws it there
//   instead (software-gl.ts, compositor2d.ts). After each present it tells the net worker, which sends `Presented`.
//
// A `VideoConfig` switches to the V path. An `Epoch` is routed by what follows it: a
// `CreateSurface` makes it the rects path's, a `Layout` passthrough's, and anything else breaks
// rule 2. The canvas keeps its last picture until the new path's first present, and its size
// changes only there, since setting it clears it; the page shows the canvas of the newest egress.
// The page creates this worker at load, through its Trusted Types policy; the net worker sends it
// the payloads, and the page the compiled WASM codecs, which this worker hands to the pool.
//
// The page's lifecycle:
// - **Hidden:** every message is applied and every video frame decoded, and nothing is drawn on
//   either canvas. A passthrough frame counts as presented all the same. Shown again, the current
//   picture is drawn at once: passthrough's composite, the newest decoded V frame, or the rects
//   surface.
// - **Away:** the WebCodecs decoder closes, and channel 17 is dropped until the next
//   `VideoConfig`, as it is from every display `Epoch` on (video.ts). Passthrough's state (WebAssembly and WebGL) stays; shown again, the page draws
//   the next frame that comes (V's key frame, or a `lean` target's repaint), not that stale one.
// - **A continuing resume** (`begin` with `continues`) keeps every path's state; any other
//   attachment starts again. An attachment's `end` closes only the decoder.
// - **A lost picture:** a reclaimed decoder (`QuotaExceededError`) closes it and drops channel 17
//   until the next `VideoConfig`; a lost WebGL context, or a passthrough H.264 decoder that fails
//   or falls silent, drops passthrough's state and its channel 16 until the next
//   `Epoch`. Either tells the page, which sends `Lost`.
// - **Away** closes passthrough's H.264 decoders too: its channel 16 is then dropped
//   until the next `Epoch`, at which a `full` primary comes back, and a `lean` one at an
//   `Epoch` its session asks for.
//
// The desktop player's attachment: `playBegin` starts every path again,
// as an attachment that doesn't continue, and clears both canvases to black; `play` hands it a
// recording's display payloads, and `drain` answers `drained` once they are applied. Its presents
// go to the page alone, never to the net port, and the H.264 watchdog doesn't run in it, since
// its fast-forward queues views on purpose. `presenting`, `presentNow`, `snapshot` and `rgb` work
// in it as they do live. A recording's display checkpoint (`checkpoint`) is read and drawn here
// too, off the page's thread, with the zstd decoder the display stream's tiles use.

import { readCheckpoint } from '../player/checkpoint.ts';
import { initSync, screen as screenPixels } from './codecs/salsa_codecs.js';
import { type Composite, Compositor, type Presenter } from './compositor.ts';
import { Compositor2d } from './compositor2d.ts';
import { decodeJpeg } from './jpeg.ts';
import { DisplayError, DisplayModel, type Present, rgbBytes } from './model.ts';
import { type Hooks, Passthrough } from './passthrough.ts';
import { Joiner } from './join.ts';
import { Pool } from './pool.ts';
import { chooseCompositor, composeParam, rendererOf } from './software-gl.ts';
import { unpackParts } from './tiles.ts';
import { UnpackError, Unpacker, isPacked } from './unpack.ts';
import { warmUp } from './warm.ts';
import { decompressExact } from './zstd.ts';
import { Pictures } from './kept.ts';
import { type Seen, UNSEEN, covers, lookAt } from './look.ts';
import type { CanvasRgb, FromDisplay, FromNet, Look, LookAsk, ReplayResult, Snapshot, ToDisplay, ToNet } from './protocol.ts';
import {
  Lateness,
  codedBox,
  colorSpaceOf,
  type DrawGeometry,
  type StillGeometry,
  VideoError,
  VideoRules,
  probeAcceleration,
} from './video.ts';
import {
  CODEC_JPEG,
  DecodeError,
  type DisplayMessage,
  type Egress,
  type Exact,
  type Screen,
  type Still,
  type VideoColor,
  type VideoMessage,
  decodeDisplay,
  decodeVideo,
  toHex,
} from '../swp/index.ts';

const model = new DisplayModel();
/** The passthrough path: its compositor, once WebGL2 and the codecs are there. */
let compositor: Presenter | null = null;
let pool: Pool | null = null;
let codecs = false;
let passthrough: Passthrough | null = null;
/** The net worker's port: payloads come in, presents go back. */
let net: MessagePort | null = null;
/** Attachments begun, counted as the net worker counts them; and whether one is attached. */
let attachment = 0;
let live = false;
/** The epochs' routing: the current epoch's path, an `Epoch` waiting for the message that
 * decides its path, the path that has applied it, and the newest epoch number. */
let route: 'rects' | 'layout' | null = null;
let held: DisplayMessage | null = null;
let heldBy: 'rects' | 'layout' | null = null;
let lastEpoch = 0;
/** A replay of the test hook's: its SHA-256s and what broke it, and its last
 * composite's RGB. */
let replay: { result: ReplayResult; last: { width: number; height: number; rgb: Uint8Array } | null } | null = null;
const rules = new VideoRules();
let canvas: OffscreenCanvas | undefined;
let context: OffscreenCanvasRenderingContext2D | null = null;
/** The surface's pixels wrapped once per surface, without a copy. */
let image: ImageData | undefined;
/** A broken rule stops everything until the next attachment. */
let broken = false;
/** The attachment's packed stream (README §6b): every attachment starts one, a continuing resume
 * too, since the edge's starts with the attachment. */
let unpacker = new Unpacker();
/** The codecs have had their warm-up (`warm.ts`). */
let warmed = false;
/** Each `Codec`'s parts joined to it (rule 9), as the stream comes; a new stream starts again. */
let joiner = new Joiner();
/** The egress last posted in this attachment, and whether its pictures are on the WebGL canvas
 * (passthrough's layout route). */
let egress: Egress | null = null;
let onGl = false;
/** Something has been drawn since the page loaded. */
let drawn = false;

/** The V path's state. */
let decoder: VideoDecoder | null = null;
/** The configured stream's geometry, and whether its first frame is still to come. */
let geometry: DrawGeometry | null = null;
let firstFrame = false;
/** Whether the 2D canvas has shown a picture: until it has, a stream's size is the canvas's as
 * soon as it is known, so that the first picture's commit carries no resize with it. */
let painted = false;
/** The passthrough canvas, and whether a layout has come for it: its size is the layout's then. */
let glCanvas: OffscreenCanvas | undefined;
let glPainted = false;
/** What `probeAcceleration` found for a codec and size: the same on every stream of the page. */
const accelerations = new Map<string, 'prefer-hardware' | 'no-preference'>();
/** Video messages waiting for the decoder's configuration, in order. */
let waiting: { m: VideoMessage; at: number }[] | null = null;
/** Each access unit in the decoder: its frame number and flags, by timestamp. */
const inFlight = new Map<number, FrameInfo>();
/** Counts attachments and configurations, so a late probe's answer is dropped. */
let generation = 0;

/** Whether pictures are drawn (false while the page is hidden), the newest V frame
 * decoded while hidden, and a rects present held back meanwhile. */
let presenting = true;
let hiddenFrame: { frame: VideoFrame; info: FrameInfo } | null = null;
/** A frame the decoder was given: its number and kind, and the parts of the picture it codes
 * (`VideoFrame.coded`; absent, all of it). */
interface FrameInfo {
  frame: number;
  /** When it arrived (the net worker's time). */
  at: number;
  key: boolean;
  refine: boolean;
  coded?: [number, number, number, number][];
}
/** `Exact` parts (the screen's own pixels, drawn over the video's picture) in the stream's order
 * with its frames: each is drawn once every frame sent before it is drawn (`after`, the last
 * frame the decoder had been given) and its PNG is decoded, and the frames sent after it wait
 * for it meanwhile (`heldFrames`), so that nothing older is ever drawn over something newer. */
let exacts: { after: number; exact: Exact; bitmap: ImageBitmap | null; failed: boolean }[] = [];
let heldFrames: { frame: VideoFrame; expected: number }[] = [];
/** The last frame given to the decoder, and the last one drawn (or kept for a hidden page). */
let lastSubmitted = 0;
let lastDrawn = 0;
/** The next frame is drawn whole, whatever it codes: the canvas doesn't show the frame before it
 * (a new stream, or a page that was hidden). */
let wholeDue = true;
/** Whether the frames are shown late: the net worker tells the server while they are. */
const lateness = new Lateness();
/** The `Exact` parts drawn: a message that drew one keeps the picture shown. */
let exactDrawn = 0;
/** The stills that have come, and the V frames drawn: a still whose decoding ends
 * after a newer still came, or after a frame was drawn, is stale. A `VideoConfig` alone doesn't
 * make it stale: until that stream's first frame, the still is the newest picture there is. */
let stillsCome = 0;
let framesDrawn = 0;
/** The newest still decoded while hidden, drawn when the page shows again. */
let hiddenStill: { bitmap: ImageBitmap; still: Still; geometry: StillGeometry } | null = null;
/** The attachment's egress is `stills`: channel 17 carries stills alone (video rule 6). */
let stillsAttachment = false;
/** The attachment asked for passthrough: its rects-path pictures are a vnc passthrough primary's
 * (the gateway serves a passthrough asker V or passthrough, never rects). */
let passthroughAttachment = false;
let rectsHeld: number | null = null;
/** The page was away: its passthrough composite isn't current (a `full` slot lapsed, and a `lean`
 * target repaints), so showing it again waits for the next frame instead of drawing it at once. */
let wasAway = false;
/** The WebGL context is lost, until it is restored; and channel 16 is dropped until the next
 * `Epoch`, since the passthrough state it builds on is gone. */
let glLost = false;
let layoutLost = false;
/** A layout epoch's messages that came while the context was lost, held for its restore, and the
 * timer that gives up on it. */
let awaitingGl: Uint8Array[] | null = null;
let awaitingTimer: ReturnType<typeof setTimeout> | undefined;
/** How long a layout epoch waits for a lost context's restore before it breaks rule 2. */
const RESTORE_WAIT_MS = 5000;
/** A JPEG being decoded on the rects path (Tight's JPEG), in its attachment's turn: the payloads
 * after it wait here, in order, and the decode's end applies it, then them. */
let jpegWait: Uint8Array[] | null = null;
let jpegDecoded: Promise<void> = Promise.resolve();
let jpegTurn = 0;
/** The display stream's messages since its `Epoch`, as the net worker counts them, and the
 * attachments that continued it. */
let displaySeq = 0;
let resumes = 0;

function post(message: FromDisplay, transfer: Transferable[] = []): void {
  self.postMessage(message, { transfer });
}

function now(): number {
  return performance.timeOrigin + performance.now();
}

/** The attachment's pictures come over `e`, on the WebGL canvas when `gl`: posted at its first
 * present, and when it changes. */
function presentedOver(e: Egress, gl = false): void {
  keepShown(gl);
  drawn = true;
  if (egress !== e || onGl !== gl) {
    egress = e;
    onGl = gl;
    post({ type: 'egress', egress: e, gl });
  }
}

function present(p: Present): void {
  const surface = model.surface;
  if (canvas === undefined || context === null || surface === null) return;
  // A vnc passthrough primary's frames are single-surface (Tight's JPEG): reported as
  // passthrough's are, hidden too, and the net worker sends `Presented` for a passthrough
  // attachment alone.
  if (live) {
    const presented: ToNet = { type: 'presented', frame: p.frame, attachment };
    net?.postMessage(presented);
  }
  if (!presenting) {
    // Hidden: drawn whole when the page shows again.
    rectsHeld = p.frame;
    return;
  }
  painted = true;
  if (image === undefined || image.data !== surface.pixels) {
    image = new ImageData(surface.pixels as Uint8ClampedArray<ArrayBuffer>, surface.width, surface.height);
  }
  if (p.whole) {
    // Setting the size clears the canvas: only here, then the whole surface.
    if (canvas.width !== p.size[0] || canvas.height !== p.size[1]) {
      canvas.width = p.size[0];
      canvas.height = p.size[1];
    }
    context.putImageData(image, 0, 0);
  } else {
    const [x, y, w, h] = p.rect;
    context.putImageData(image, 0, 0, x, y, w, h);
  }
  presentedOver(live && passthroughAttachment ? 'passthrough' : 'rects');
  post({ type: 'present', frame: p.frame, at: now(), refine: false, key: false });
}

/** A rule broke: everything stops until the next attachment, and the page closes the
 * connection. */
function invalid(reason: string): void {
  if (broken) return;
  broken = true;
  closeDecoder();
  if (replay !== null) {
    replay.result.error = reason;
    return;
  }
  post({ type: 'invalid', reason });
}

/** A live attachment's passthrough presents: shown, reported to the page, and to the net worker
 * for `Presented`. */
const liveHooks: Hooks = {
  presented(frame: number, shown: boolean): void {
    if (shown) {
      presentedOver('passthrough', true);
      post({ type: 'present', frame, at: now(), refine: false, key: false });
    }
    postPassthroughStats();
    if (live) {
      const presented: ToNet = { type: 'presented', frame, attachment };
      net?.postMessage(presented);
    }
  },
  invalid,
  lost: () => pictureLost(),
};

function postPassthroughStats(): void {
  const stats = passthrough?.stats() ?? null;
  post({ type: 'passthrough', stats: stats === null ? null : { ...stats, displaySeq, resumes } });
}

/** The desktop player's presents: live ones', which go to the net port only while
 * `live`, and so never in the player's attachment; the H.264 watchdog off. */
const playHooks: Hooks = { ...liveHooks, noWatchdog: true };
/** Whether the player's attachment is the current one. */
let playing = false;
/** The current attachment's hooks, which `dropLayout` begins passthrough with again. */
let attachmentHooks: Hooks = liveHooks;

/** Clears a canvas to black, keeping its size. */
function black(c: OffscreenCanvas | undefined, ctx: OffscreenCanvasRenderingContext2D | null): void {
  if (c === undefined || ctx === null) return;
  ctx.fillStyle = '#000';
  ctx.fillRect(0, 0, c.width, c.height);
}

/** The player's attachment begins: every path starts again, and both
 * canvases go black. */
function playBegin(): void {
  live = false;
  playing = true;
  wasAway = false;
  drawn = false;
  startAgain(playHooks);
  black(canvas, context);
  compositor?.clear();
}

/** Resolves once every payload handed over so far is applied: passthrough's queued steps, the
 * rects path's JPEGs and what waits behind them, and a V decoder's (none in a recording, whose
 * display records hold no channel 17). */
async function drained(): Promise<void> {
  await passthrough?.idle();
  while (jpegWait !== null) await jpegDecoded;
}

/** A replay's presents: the composite's SHA-256 after each, and nothing reported. */
const replayHooks: Hooks = {
  async presented(): Promise<void> {
    const c = passthrough?.compositeNow() ?? null;
    if (c === null || replay === null) return;
    const rgb = rgbBytes(c);
    replay.last = { width: c.width, height: c.height, rgb };
    replay.result.shas.push(await sha256(rgb));
  },
  invalid,
  // A replay has no page to lose its picture: what would lose it stops the replay.
  lost: (reason) => invalid(reason),
  everyFrame: true,
  // It hands the decoder every view at once, as the player's fast-forward does,
  // so a view may wait over the watchdog's second behind the others. A decoder error still stops it.
  noWatchdog: true,
};

/** An attachment's edge, or a replay's: every path starts again, at an `Epoch`. */
function startAgain(hooks: Hooks): void {
  attachmentHooks = hooks;
  closeDecoder();
  broken = false;
  egress = null;
  onGl = false;
  // Nothing kept is shown any more, until the attachment's first picture is.
  shown?.clear();
  changedAt = Date.now();
  model.begin();
  rules.begin(stillsAttachment);
  route = null;
  held = null;
  heldBy = null;
  lastEpoch = 0;
  layoutLost = false;
  if (awaitingGl !== null) {
    awaitingGl = null;
    clearTimeout(awaitingTimer);
  }
  rectsHeld = null;
  jpegWait = null;
  jpegTurn += 1;
  displaySeq = 0;
  joiner = new Joiner();
  passthrough?.begin(hooks);
}

/** One display message, routed by its epoch's shape. Throws a
 * `DisplayError` for a broken rule. */
function display(m: DisplayMessage): Present | null {
  if (layoutLost && m.type !== 'Epoch') return null;
  if (m.type === 'Epoch') {
    if (m.epoch <= lastEpoch) throw new DisplayError(1, `epoch ${m.epoch} after ${lastEpoch}`);
    if (layoutLost) {
      // The lost context's epoch ended: what it built is gone already.
      layoutLost = false;
      route = null;
    }
    // The path of the epoch that ends checks it (an Epoch inside a frame) and starts again.
    if (route === 'rects') model.apply(m);
    if (route === 'layout') passthrough!.apply(m);
    heldBy = route;
    held = m;
    route = null;
    lastEpoch = m.epoch;
    // Either path: a V stream's decoder goes, and the canvas keeps its picture meanwhile. Channel
    // 17 waits for a VideoConfig: over WebTransport a V frame sent before this Epoch can arrive
    // after it.
    closeDecoder();
    rules.close(true);
    post({ type: 'epoch', epoch: m.epoch });
    return null;
  }
  if (held !== null && m.type === 'Layout' && glLost && passthrough !== null && replay === null && compositor?.recover() !== true) {
    // The context's restore hasn't come yet: the epoch waits for it, from this message on.
    throw new AwaitGl();
  }
  if (held !== null) {
    const epoch = held;
    held = null;
    if (m.type === 'CreateSurface') {
      route = 'rects';
      if (heldBy !== 'rects') model.apply(epoch);
    } else if (m.type === 'Layout') {
      if (passthrough === null || glLost) {
        throw new DisplayError(2, "a layout epoch, which this browser doesn't compose (no WebGL2 or WASM codecs)");
      }
      route = 'layout';
      if (heldBy !== 'layout') passthrough.apply(epoch);
    } else {
      throw new DisplayError(2, `a ${m.type} after an Epoch, which neither a CreateSurface nor a Layout follows`);
    }
  }
  if (route === 'layout') {
    passthrough!.apply(m);
    return null;
  }
  return model.apply(m);
}

function closeDecoder(): void {
  generation++;
  if (decoder !== null && decoder.state !== 'closed') decoder.close();
  hiddenFrame?.frame.close();
  hiddenFrame = null;
  hiddenStill?.bitmap.close();
  hiddenStill = null;
  for (const e of exacts) e.bitmap?.close();
  exacts = [];
  for (const h of heldFrames) h.frame.close();
  heldFrames = [];
  lastSubmitted = 0;
  lastDrawn = 0;
  wholeDue = true;
  lateness.reset();
  decoder = null;
  geometry = null;
  waiting = null;
  inFlight.clear();
}

/** A decoded frame: drawn at once, its picture over the whole canvas. */
function draw(frame: VideoFrame, expected: number): void {
  const info = inFlight.get(frame.timestamp);
  // A frame sent after an `Exact` part that isn't drawn yet waits for it.
  const first = exacts[0];
  if (expected === generation && info !== undefined && first !== undefined && info.frame > first.after) {
    heldFrames.push({ frame, expected });
    return;
  }
  inFlight.delete(frame.timestamp);
  const g = geometry;
  if (expected !== generation || canvas === undefined || context === null || g === null || info === undefined) {
    frame.close();
    return;
  }
  lastDrawn = info.frame;
  if (!presenting) {
    // Hidden: the newest decoded frame waits for the page to show again, and is drawn whole.
    hiddenFrame?.frame.close();
    hiddenFrame = { frame, info };
    wholeDue = true;
    lateness.reset();
  } else {
    drawFrame(frame, info, g);
  }
  drawExacts();
}

/** Draws the `Exact` parts whose turn has come, in order, then the frames that waited for them. */
function drawExacts(): void {
  let fresh = false;
  const drawnBefore = exactDrawn;
  for (let e = exacts[0]; e !== undefined && lastDrawn >= e.after && (e.bitmap !== null || e.failed); e = exacts[0]) {
    exacts.shift();
    if (e.bitmap === null) continue;
    const g = geometry;
    const { x, y, width, height } = e.exact;
    // Over the stream's own picture alone: one pixel of it a pixel of the surface, on a page
    // that shows it (a hidden page's next frame is drawn whole, over everything).
    const fits =
      g !== null && g.pictureWidth === g.width && g.pictureHeight === g.height && x + width <= g.width && y + height <= g.height;
    if (fits && presenting && !wholeDue && canvas !== undefined && context !== null && e.bitmap.width === width && e.bitmap.height === height) {
      context.drawImage(e.bitmap, x, y);
      exactDrawn += 1;
      fresh ||= e.exact.fresh === true;
    }
    e.bitmap.close();
  }
  // A change of the screen that came as it is, with no frame of it: the picture after the last
  // frame drawn, presented now.
  if (exactDrawn !== drawnBefore) keepShown(false);
  if (fresh) post({ type: 'present', frame: lastDrawn, at: now(), refine: false, key: false });
  if (heldFrames.length === 0) return;
  const held = heldFrames;
  heldFrames = [];
  for (const h of held) draw(h.frame, h.expected);
}

/** An `Exact` part: its PNG is decoded, or its zstd frame unpacked to exactly its pixels, and it
 * is drawn in its turn (`drawExacts`). */
function onExact(exact: Exact): void {
  const entry: (typeof exacts)[number] = { after: lastSubmitted, exact, bitmap: null, failed: false };
  exacts.push(entry);
  const mine = generation;
  const { width, height, data } = exact;
  // (A frame that isn't exactly the part's pixels is a part that failed, as a PNG that doesn't
  // decode is.)
  const pixels = exact.zstd ? decompressExact(data, width * height * 4) : undefined;
  (pixels === null
    ? Promise.reject()
    : createImageBitmap(pixels ? new ImageData(new Uint8ClampedArray(pixels.buffer as ArrayBuffer), width, height) : new Blob([data as Uint8Array<ArrayBuffer>], { type: 'image/png' }))
  ).then(
    (bitmap) => {
      if (mine !== generation) {
        bitmap.close();
        return;
      }
      entry.bitmap = bitmap;
      drawExacts();
    },
    () => {
      entry.failed = true;
      if (mine === generation) drawExacts();
    },
  );
}

/** A `Screen` that came before the WASM codecs did, until they come, a frame or a still is
 * drawn, or the attachment ends. */
let screenWaits: Screen | null = null;

/** A `Screen`: the desktop's first picture as it is, put on the canvas ahead of its stream's key
 * frame, which then draws over it, and ahead of the stream's `VideoConfig` where that hasn't
 * come (the rules pass none after a frame). The WASM codecs make the surface of its tiles (a
 * JavaScript decoder's first megabytes run as cold code, and took as long as the key frame's
 * way round). A page that is hidden draws none, and tiles that aren't the surface's pixels are
 * no picture. Neither breaks a rule: the key frame is the first picture then. */
function onScreen(screen: Screen): void {
  if (canvas === undefined || context === null || !presenting) return;
  if (!codecs) {
    // Ahead of the codecs (a page that loaded on its session compiles them meanwhile): drawn
    // when they come, if the stream's first frame hasn't been by then.
    screenWaits = screen;
    return;
  }
  let pixels: Uint8Array;
  try {
    pixels = screenPixels(screen.width, screen.height, Uint32Array.from(screen.tiles.flat()), screen.data);
  } catch {
    return;
  }
  // The canvas takes the surface's size here, if it hasn't (the size the desktop had last time,
  // or its config's): as the stream's first frame would give it. The page hears of it as at a
  // config.
  if (canvas.width !== screen.width || canvas.height !== screen.height) {
    canvas.width = screen.width;
    canvas.height = screen.height;
  }
  if (geometry === null) post({ type: 'surface', width: screen.width, height: screen.height });
  context.putImageData(new ImageData(new Uint8ClampedArray(pixels.buffer as ArrayBuffer, pixels.byteOffset, pixels.length), screen.width, screen.height), 0, 0);
  painted = true;
  presentedOver('v');
  post({ type: 'screen', at: now() });
}

function drawFrame(frame: VideoFrame, info: FrameInfo, g: DrawGeometry): void {
  if (canvas === undefined || context === null) {
    frame.close();
    return;
  }
  painted = true;
  screenWaits = null;
  if (firstFrame) {
    // The new stream's first picture: only now may the canvas take its size, which clears it.
    firstFrame = false;
    if (canvas.width !== g.width || canvas.height !== g.height) {
      canvas.width = g.width;
      canvas.height = g.height;
    }
  }
  // A frame that says what it codes shows the frame before it everywhere else: only that is
  // drawn, and what the canvas has of an `Exact` part elsewhere stays. Whole when the canvas
  // doesn't show the frame before it, or the picture isn't the surface's size.
  const unscaled = g.pictureWidth === g.width && g.pictureHeight === g.height;
  if (info.coded !== undefined && !wholeDue && unscaled) {
    // From a view of the frame that is the rects' box alone, where that is a part of it
    // (video.ts, `codedBox`); a browser that makes no such view draws from the frame.
    const box = codedBox(info.coded, g.width, g.height);
    let [from, bx, by]: [VideoFrame, number, number] = [frame, 0, 0];
    if (box !== null) {
      try {
        from = new VideoFrame(frame, { visibleRect: { x: box[0], y: box[1], width: box[2], height: box[3] }, displayWidth: box[2], displayHeight: box[3] });
        [bx, by] = [box[0], box[1]];
      } catch {
        from = frame;
      }
    }
    for (const [x, y, w, h] of info.coded) {
      const [cw, ch] = [Math.min(w, g.width - x), Math.min(h, g.height - y)];
      if (cw > 0 && ch > 0) context.drawImage(from, x - bx, y - by, cw, ch, x, y, cw, ch);
    }
    if (from !== frame) from.close();
  } else {
    context.drawImage(frame, 0, 0, g.pictureWidth, g.pictureHeight, 0, 0, g.width, g.height);
  }
  wholeDue = false;
  frame.close();
  framesDrawn += 1;
  presentedOver('v');
  const at = now();
  post({ type: 'present', frame: info.frame, at, refine: info.refine, key: info.key });
  // A decoder, or a page, that doesn't keep up: the server makes fewer pictures for it.
  const ms = lateness.shown(info.at, at);
  if (ms !== null && live) {
    const late: ToNet = { type: 'late', frame: info.frame, ms, attachment };
    net?.postMessage(late);
  }
}

/** A still, decoded with `createImageBitmap` and drawn over the whole surface. A newer
 * still, a V frame drawn, or a new attachment before it decodes makes it stale, and it is
 * dropped: something newer is on the canvas, or coming. The joiner's `VideoConfig` and key frame
 * often come while it decodes, and it is drawn until that frame is. One that doesn't decode is
 * counted and dropped, never a broken rule. */
async function onStill(still: Still, g: StillGeometry): Promise<void> {
  const mine = ++stillsCome;
  const drawn = framesDrawn;
  const of = attachment;
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(new Blob([still.data as Uint8Array<ArrayBuffer>], { type: 'image/jpeg' }));
  } catch {
    post({ type: 'stillFailed' });
    return;
  }
  if (mine !== stillsCome || drawn !== framesDrawn || of !== attachment || canvas === undefined || context === null) {
    bitmap.close();
    return;
  }
  if (!presenting) {
    hiddenStill?.bitmap.close();
    hiddenStill = { bitmap, still, geometry: g };
    return;
  }
  drawStill(bitmap, still, g);
}

function drawStill(bitmap: ImageBitmap, still: Still, g: StillGeometry): void {
  if (canvas === undefined || context === null) {
    bitmap.close();
    return;
  }
  painted = true;
  screenWaits = null;
  if (canvas.width !== g.width || canvas.height !== g.height) {
    canvas.width = g.width;
    canvas.height = g.height;
    post({ type: 'surface', width: g.width, height: g.height });
  }
  context.drawImage(bitmap, 0, 0, g.imageWidth, g.imageHeight, 0, 0, g.width, g.height);
  bitmap.close();
  // The attachment's egress, which a still doesn't change: `stills`, or V's.
  presentedOver(stillsAttachment ? 'stills' : 'v');
  post({ type: 'still', source: still.source, reason: still.reason, at: now(), width: still.width, height: still.height });
}

/** Configures a decoder for a `VideoConfig`'s stream; the messages after it wait meanwhile. */
async function configure(codec: string, g: DrawGeometry, color: VideoColor): Promise<void> {
  closeDecoder();
  const mine = generation;
  waiting = [];
  const base = { codec, codedWidth: g.codedWidth, codedHeight: g.codedHeight, optimizeForLatency: true };
  const key = `${codec} ${g.codedWidth}x${g.codedHeight}`;
  const acceleration = accelerations.get(key) ?? (await probeAcceleration((c) => VideoDecoder.isConfigSupported(c), base));
  if (mine !== generation) return;
  if (acceleration !== null) accelerations.set(key, acceleration);
  if (acceleration === null) {
    invalid(`rule 4: the decoder doesn't accept ${codec} at ${g.codedWidth}x${g.codedHeight}`);
    return;
  }
  decoder = new VideoDecoder({
    output: (frame) => draw(frame, mine),
    error: (e) => decoderFailed(e, mine),
  });
  decoder.configure({ ...base, hardwareAcceleration: acceleration, colorSpace: colorSpaceOf(color) });
  geometry = g;
  firstFrame = true;
  post({
    type: 'video',
    stream: {
      codec,
      width: g.width,
      height: g.height,
      pictureWidth: g.pictureWidth,
      pictureHeight: g.pictureHeight,
      acceleration,
      color,
    },
  });
  const queued = waiting;
  waiting = null;
  // In order; a VideoConfig among them makes the rest wait for its decoder in turn.
  for (const { m, at } of queued) {
    if (broken) return;
    onVideo(m, at);
  }
}

/** The decoder's `error` callback (and the test hook's `reclaimDecoder`, through it). Chromium
 * reclaiming a codec (`QuotaExceededError`) loses the picture, and the stream starts again at the
 * next `VideoConfig`; any other failure breaks rule 4. */
function decoderFailed(e: DOMException, mine: number): void {
  if (mine !== generation) return;
  if (e.name === 'QuotaExceededError') {
    closeDecoder();
    rules.close();
    post({ type: 'lost' });
    return;
  }
  invalid(`rule 4: the decoder failed: ${e.message}`);
}

function onVideo(m: VideoMessage, at: number): void {
  if (waiting !== null) {
    waiting.push({ m, at });
    return;
  }
  let step;
  try {
    step = rules.apply(m);
  } catch (e) {
    if (!(e instanceof VideoError)) throw e;
    invalid(e.message);
    return;
  }
  // Away, reclaimed, or past an Epoch: nothing until the stream starts again.
  if (step.type === 'drop') return;
  if (step.type === 'still') {
    // A still ends the stream (rule 5): the decoder goes, and the canvas keeps the still until the
    // next VideoConfig's first frame.
    closeDecoder();
    void onStill(step.still, step.geometry);
    return;
  }
  if (step.type === 'exact') {
    onExact(step.exact);
    return;
  }
  if (step.type === 'screen') {
    onScreen(step.screen);
    return;
  }
  if (step.type === 'config') {
    // The slot went to V: its passthrough stream, if any, is over.
    displaySeq = 0;
    post({ type: 'surface', width: step.geometry.width, height: step.geometry.height });
    // A canvas that has shown nothing yet has nothing a resize would clear: it takes the
    // stream's size now, ahead of the first picture.
    const g = step.geometry;
    if (canvas !== undefined && !painted && (canvas.width !== g.width || canvas.height !== g.height)) {
      canvas.width = g.width;
      canvas.height = g.height;
    }
    void configure(step.config.codec, step.geometry, step.config.color ?? 'bt709-full');
    return;
  }
  if (decoder === null || decoder.state !== 'configured') {
    invalid('rule 4: a frame with no decoder configured');
    return;
  }
  const timestamp = step.frame * 1000;
  inFlight.set(timestamp, { frame: step.frame, at, key: step.key, refine: step.refine, ...(step.coded === undefined ? {} : { coded: step.coded }) });
  lastSubmitted = step.frame;
  try {
    decoder.decode(new EncodedVideoChunk({ type: step.key ? 'key' : 'delta', timestamp, data: step.data }));
  } catch (e) {
    invalid(`rule 4: ${e instanceof Error ? e.message : String(e)}`);
  }
}

function onNet(message: FromNet): void {
  switch (message.type) {
    case 'begin':
      // An attachment: every path starts again, unless it continues the display stream after a
      // resume, which keeps the passthrough state.
      attachment += 1;
      screenWaits = null;
      unpacker.end();
      unpacker = new Unpacker();
      live = true;
      playing = false;
      stillsAttachment = message.stills === true;
      passthroughAttachment = message.passthrough === true;
      if (message.continues === true && route === 'layout' && !broken && !layoutLost) {
        resumes += 1;
        postPassthroughStats();
        return;
      }
      startAgain(liveHooks);
      return;
    case 'end':
      // The attachment's end: the decoder goes, and the rest waits for the next one, which may
      // continue it.
      live = false;
      screenWaits = null;
      closeDecoder();
      return;
    case 'video':
      if (broken) return;
      try {
        onVideo(decodeVideo(message.payload), message.at);
      } catch (e) {
        if (!(e instanceof DecodeError)) throw e;
        invalid(`a video message that doesn't decode: ${e.code}`);
      }
      return;
    case 'warm':
      // Once for the worker: the browser keeps what it compiled.
      if (codecs && !warmed && !live) {
        warmed = true;
        warmUp(() => live);
      }
      return;
    case 'messages':
      // What one read of the link gave: each as it came, in this one task. The steps they queue
      // (a codec's upload, a frame's present) run after the last, so of two frames that came
      // together only the second is presented.
      for (const payload of message.payloads) onMessage(payload);
      return;
  }
}

/** One display-channel payload of the attachment, as the net worker gave it. */
function onMessage(payload: Uint8Array): void {
  if (broken) return;
  // Unpacked as it comes, whatever happens to it next, so that the stream stays whole.
  let payloads = [payload];
  if (isPacked(payload)) {
    try {
      payloads = unpacker.unpackAll(payload);
    } catch (e) {
      if (e instanceof UnpackError) invalid(e.message);
      else if (e instanceof DecodeError) invalid(`a message that doesn't decode: ${e.code}`);
      else throw e;
      return;
    }
  }
  if (replay !== null || playing) return;
  for (const one of payloads) onDisplay(one);
}

/** One display-channel payload, live or replayed. */
function onDisplay(payload: Uint8Array): void {
  if (awaitingGl !== null) {
    awaitingGl.push(payload);
    return;
  }
  if (jpegWait !== null) {
    jpegWait.push(payload);
    return;
  }
  // Counted as the net worker counts it: every message adds one, from 0,
  // so the stream's first `Epoch` is message 1 and a later one is one more.
  displaySeq += 1;
  try {
    // A part waits for its Codec, which comes with every part's bytes.
    const m = joiner.join(decodeDisplay(payload));
    if (m === null) return;
    if (m.type === 'Codec' && m.codec === CODEC_JPEG && route === 'rects') {
      awaitJpeg(m);
      return;
    }
    const presented = display(m);
    if (m.type === 'CreateSurface' && route === 'rects') post({ type: 'surface', width: m.width, height: m.height });
    // (A layout's pictures come on the WebGL canvas: the page shows it ahead of the first.)
    if (m.type === 'Layout') {
      glPainted = true;
      post({ type: 'surface', width: m.width, height: m.height, gl: true });
    }
    if (presented !== null && replay === null) present(presented);
  } catch (e) {
    if (e instanceof AwaitGl) {
      awaitGl(payload);
      return;
    }
    let reason: string;
    if (e instanceof DisplayError) reason = e.message;
    else if (e instanceof DecodeError) reason = `a message that doesn't decode: ${e.code}`;
    else throw e;
    invalid(reason);
  }
}

/** Tight's JPEG on the rects path: decoded off the message order, then applied in it, with what
 * came after it. One that doesn't decode breaks rule 6. */
function awaitJpeg(m: Extract<DisplayMessage, { type: 'Codec' }>): void {
  const turn = jpegTurn;
  jpegWait = [];
  jpegDecoded = decodeJpeg(m.payload, m.width, m.height).then(
    (rgba) => {
      if (turn !== jpegTurn) return;
      const waiting = jpegWait ?? [];
      jpegWait = null;
      try {
        model.apply(m, rgba);
      } catch (e) {
        if (!(e instanceof DisplayError)) throw e;
        invalid(e.message);
        return;
      }
      post({ type: 'jpeg' });
      // In order; another JPEG among them holds the rest behind it again (onDisplay).
      for (const payload of waiting) {
        if (broken) return;
        onDisplay(payload);
      }
    },
    (e: unknown) => {
      if (turn !== jpegTurn) return;
      jpegWait = null;
      invalid(e instanceof Error ? e.message : String(e));
    },
  );
}

/** The canvas's RGB bytes, rows top to bottom; null before anything was drawn. */
async function canvasRgb(): Promise<{ width: number; height: number; rgb: Uint8Array } | null> {
  if (onGl) {
    const c = (await passthrough?.composite()) ?? null;
    return c === null ? null : { width: c.width, height: c.height, rgb: rgbBytes(c) };
  }
  if (!drawn || canvas === undefined || context === null) return null;
  const { width, height } = canvas;
  const pixels = context.getImageData(0, 0, width, height).data;
  return { width, height, rgb: rgbBytes({ width, height, pixels }) };
}

function base64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

async function sha256(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', bytes as Uint8Array<ArrayBuffer>);
  return toHex(new Uint8Array(digest));
}

async function snapshot(): Promise<Snapshot> {
  if (egress === 'v' || onGl) {
    const c = await canvasRgb();
    return c === null ? null : { width: c.width, height: c.height, rgbSha256: await sha256(c.rgb) };
  }
  const s = model.surface;
  if (s === null) return null;
  return { width: s.width, height: s.height, rgbSha256: await sha256(rgbBytes(s)) };
}

async function rgb(): Promise<CanvasRgb> {
  const c = await canvasRgb();
  return c === null ? null : { width: c.width, height: c.height, rgb: base64(c.rgb) };
}

/** The pictures shown last, while a demonstration goes on (null: none does), and when the canvas
 * last changed. */
let shown: Pictures<OffscreenCanvas | Composite> | null = null;
let changedAt = 0;

/** A demonstration begins: what is shown is kept from now on, first of all what is shown already,
 * since a still screen changes first with what the person does. */
function watchShown(): void {
  if (shown !== null) return;
  const mine = new Pictures<OffscreenCanvas | Composite>((picture) => {
    // Its pixels go now, not when it is collected.
    if (picture instanceof OffscreenCanvas) [picture.width, picture.height] = [0, 0];
  });
  shown = mine;
  if (!drawn) return;
  if (!onGl) {
    copyShown(false);
    return;
  }
  // The WebGL canvas's is read between two frames: not kept if it is another by then.
  const at = changedAt;
  void passthrough?.composite().then((c) => {
    if (c !== null && shown === mine && changedAt === at) mine.keep(at, c, c.pixels.length);
  });
}

/** The demonstration's end. */
function unwatchShown(): void {
  shown?.clear();
  [shown, looked] = [null, UNSEEN];
}

/** What is shown changed, just now, on the WebGL canvas when `gl`. */
function keepShown(gl: boolean): void {
  changedAt = Date.now();
  copyShown(gl);
}

function copyShown(gl: boolean): void {
  if (shown === null) return;
  if (gl) {
    const c = passthrough?.compositeNow() ?? null;
    if (c !== null) shown.keep(changedAt, c, c.pixels.length);
  } else if (canvas !== undefined) {
    const { width, height } = canvas;
    const picture = new OffscreenCanvas(width, height);
    picture.getContext('2d')!.drawImage(canvas, 0, 0);
    shown.keep(changedAt, picture, width * height * 4);
  }
}

/** What was shown at `asked` (`Date.now()`, the page's clock too); or, `sure` being false, what is
 * shown now, when that isn't kept. */
function canvasAsOf(asked: number): Seen {
  const was = shown?.asOf(asked) ?? null;
  if (was === null) return { read: canvasRgb(), sure: false };
  const { width, height } = was;
  const pixels = was instanceof OffscreenCanvas ? was.getContext('2d')!.getImageData(0, 0, width, height).data : was.pixels;
  return { read: Promise.resolve({ width, height, rgb: rgbBytes({ width, height, pixels }) }), sure: true };
}

/** The canvas as it was before the typing going on, kept only while looks are asked what was
 * typed. */
let looked: Seen = UNSEEN;

function look(ask: LookAsk, asked: number): Promise<Look | null> {
  const before = looked;
  const now = canvasAsOf(asked);
  if (ask.typed !== undefined) watchShown();
  if (ask.goesOn !== true) looked = ask.typed === undefined ? UNSEEN : now;
  return lookAt(now, before, ask, base64);
}

/** The `.swpd` file's messages: the line `salsa-display 1`, then each message as a 4-byte
 * little-endian length and its bytes. */
function swpdMessages(file: Uint8Array): Uint8Array[] {
  const header = new TextEncoder().encode('salsa-display 1\n');
  if (file.length < header.length || header.some((b, i) => file[i] !== b)) {
    throw new Error('not a .swpd file: its first line isn\'t "salsa-display 1"');
  }
  return unpackParts(file.subarray(header.length), 'a record').map((m) => m.slice());
}

/** The test hook's replay: the file's messages as an attachment of their own,
 * on a page with no desktop session attached. It draws on this worker's canvas and sends nothing. */
async function replayDisplay(file: Uint8Array, lastRgb: boolean): Promise<ReplayResult> {
  if (live) return { shas: [], error: 'a desktop session is attached', lastRgb: null };
  if (passthrough === null) {
    return { shas: [], error: "this browser doesn't compose passthrough (no WebGL2 or WASM codecs)", lastRgb: null };
  }
  const result: ReplayResult = { shas: [], error: null, lastRgb: null };
  const run: NonNullable<typeof replay> = { result, last: null };
  replay = run;
  startAgain(replayHooks);
  try {
    for (const payload of swpdMessages(file)) {
      if (broken) break;
      onDisplay(payload);
    }
    await drained();
  } catch (e) {
    result.error ??= e instanceof Error ? e.message : String(e);
  } finally {
    replay = null;
    startAgain(liveHooks);
  }
  const last = run.last;
  if (lastRgb && last !== null) result.lastRgb = { width: last.width, height: last.height, rgb: base64(last.rgb) };
  return result;
}

/** The page shows again: its current picture, drawn now. */
function presentNow(): void {
  const away = wasAway;
  wasAway = false;
  if (route === 'layout') {
    if (!away) passthrough?.presentNow();
    return;
  }
  if (hiddenFrame !== null && geometry !== null) {
    const { frame, info } = hiddenFrame;
    hiddenFrame = null;
    drawFrame(frame, info, geometry);
    return;
  }
  if (hiddenStill !== null) {
    const { bitmap, still, geometry: g } = hiddenStill;
    hiddenStill = null;
    drawStill(bitmap, still, g);
    return;
  }
  const surface = model.surface;
  if (rectsHeld !== null && surface !== null) {
    const frame = rectsHeld;
    rectsHeld = null;
    present({ frame, whole: true, size: [surface.width, surface.height], rect: [0, 0, surface.width, surface.height] });
  }
}

/** On the layout route (or held for it), the passthrough state goes and channel 16 waits for the
 * next `Epoch`. */
function dropLayout(): void {
  if (route === 'layout' || held !== null) {
    layoutLost = true;
    passthrough?.begin(attachmentHooks);
  }
}

/** The compositor's context was lost: the passthrough state goes, channel 16
 * waits for the next `Epoch`, and the page sends `Lost`. */
function contextLost(): void {
  glLost = true;
  dropLayout();
  post({ type: 'lost' });
}

/** A passthrough H.264 decoder failed, or a view's picture didn't come in time: as for a
 * lost context, the passthrough state goes, channel 16 waits for the next `Epoch`, and the page
 * sends `Lost`. A `full` primary goes to V, and comes back at the next `Epoch`. */
function pictureLost(): void {
  dropLayout();
  postPassthroughStats();
  post({ type: 'lost' });
}

/** The context is back, its GL resources made again: the next layout epoch composes. */
function contextRestored(): void {
  glLost = false;
  const waiting = awaitingGl;
  if (waiting === null) return;
  awaitingGl = null;
  clearTimeout(awaitingTimer);
  // In order; a message that waits again holds the rest behind it (onDisplay).
  for (const payload of waiting) {
    if (broken) return;
    onDisplay(payload);
  }
}

/** The renderer's name, from a scratch canvas's WebGL2 context, lost again at once (contexts are
 * scarce); null with no WebGL2. */
function scratchRenderer(): string | null {
  try {
    const gl = new OffscreenCanvas(1, 1).getContext('webgl2');
    if (gl === null) return null;
    const name = rendererOf(gl);
    gl.getExtension('WEBGL_lose_context')?.loseContext();
    return name;
  } catch {
    return null;
  }
}

/** The passthrough canvas's compositor (software-gl.ts): the WebGL2 one, or the 2D one where
 * WebGL is rendered in software, or the one the page's `salsa.compose` names. The canvas gets one
 * context, of one kind: the WebGL2 one is asked for first where the renderer's name doesn't say
 * software, without a major performance caveat, and a canvas that gave none still gives a 2D one. */
function makeCompositor(target: OffscreenCanvas, asked: string | null | undefined): Presenter | null {
  const events = { lost: contextLost, restored: contextRestored };
  const name = scratchRenderer();
  let gl: Compositor | null = null;
  const chosen = chooseCompositor(composeParam(asked), name, () => {
    gl = Compositor.create(target, events, true);
    return gl !== null;
  });
  if (chosen === null) return null;
  if (chosen === 'gl') return gl ?? Compositor.create(target, events);
  return Compositor2d.create(target, `2D canvas (WebGL: ${name})`);
}

/** A layout epoch's `Layout` came while the context is lost: it and what follows wait for the
 * restore, the `Epoch` before it already applied. */
class AwaitGl extends Error {}

function awaitGl(layout: Uint8Array): void {
  // The Layout is counted again when it is applied.
  displaySeq -= 1;
  awaitingGl = [layout];
  awaitingTimer = setTimeout(() => {
    if (awaitingGl === null) return;
    awaitingGl = null;
    invalid("rule 2: a layout epoch, which this browser doesn't compose (its WebGL context is lost)");
  }, RESTORE_WAIT_MS);
}

self.addEventListener('message', (e: MessageEvent<ToDisplay>) => {
  const message = e.data;
  switch (message.type) {
    case 'init':
      if (canvas !== undefined) return;
      canvas = message.canvas;
      context = canvas.getContext('2d', { alpha: false });
      // The passthrough canvas's context: made once per page (WebGL contexts are scarce).
      glCanvas = message.gl;
      compositor = makeCompositor(message.gl, message.compose);
      pool = new Pool(message.pool);
      post({ type: 'gl', webgl2: compositor !== null, renderer: compositor?.renderer ?? null });
      net = message.port;
      message.port.addEventListener('message', (m: MessageEvent<FromNet>) => onNet(m.data));
      message.port.start();
      break;
    case 'size': {
      // A canvas that has shown nothing has nothing a new size would clear.
      const sized = message.gl === true ? (glPainted ? undefined : glCanvas) : painted ? undefined : canvas;
      if (sized !== undefined && (sized.width !== message.width || sized.height !== message.height)) {
        sized.width = message.width;
        sized.height = message.height;
      }
      break;
    }
    case 'codecs':
      if (message.module !== null && !codecs) {
        try {
          initSync({ module: message.module });
          codecs = true;
          pool?.module(message.module);
        } catch {
          codecs = false;
        }
      }
      if (codecs && compositor !== null && pool !== null && passthrough === null) {
        passthrough = new Passthrough(compositor, pool, liveHooks);
      }
      post({ type: 'codecs', wasm: codecs, pool: pool?.size ?? 0 });
      if (codecs && screenWaits !== null) {
        const screen = screenWaits;
        screenWaits = null;
        onScreen(screen);
      }
      break;
    case 'replay':
      void replayDisplay(message.swpd, message.lastRgb).then((answer) => post({ type: 'answer', id: message.id, answer }));
      break;
    case 'presenting':
      presenting = message.on;
      if (passthrough !== null) passthrough.presenting = message.on;
      post({ type: 'presenting', on: message.on });
      break;
    case 'presentNow':
      presentNow();
      break;
    case 'closeDecoder':
      // Away: the decoder goes before Chromium reclaims it, and channel 17 waits for a VideoConfig.
      // Passthrough's H.264 decoders go too, and its channel 16 waits for an Epoch.
      closeDecoder();
      rules.close();
      wasAway = true;
      if ((passthrough?.closeH264() ?? 0) > 0) dropLayout();
      break;
    case 'reclaimDecoder':
      // The test hook: Chromium's reclamation, through the same path, of V's decoder and of every
      // passthrough H.264 decoder.
      if (decoder !== null) {
        const mine = generation;
        decoder.close();
        decoderFailed(new DOMException('Codec reclaimed due to inactivity.', 'QuotaExceededError'), mine);
      }
      passthrough?.reclaimH264();
      break;
    case 'loseGl':
      compositor?.loseContext();
      break;
    case 'playBegin':
      playBegin();
      break;
    case 'play':
      if (!playing) break;
      for (const payload of message.payloads) {
        if (broken) break;
        onDisplay(payload);
      }
      break;
    case 'drain': {
      // Every payload before it was applied, in order, by the case above; passthrough's steps
      // run after (its chain), so this answers once they have.
      const id = message.id;
      void drained().then(() => post({ type: 'drained', id }));
      break;
    }
    case 'snapshot':
      void snapshot().then((answer) => post({ type: 'answer', id: message.id, answer }));
      break;
    case 'look':
      // One that can't be made is none.
      void look(message.ask, message.asked).catch(() => null).then((answer) => post({ type: 'answer', id: message.id, answer }));
      break;
    case 'covers':
      // Asked for none as a demonstration begins, and with null at its end.
      if (message.fields === null) unwatchShown();
      else watchShown();
      void covers(message.fields).catch(() => []).then((answer) => post({ type: 'answer', id: message.id, answer }));
      break;
    case 'rgb':
      void rgb().then((answer) => post({ type: 'answer', id: message.id, answer }));
      break;
    case 'checkpoint':
      try {
        const answer = readCheckpoint(message.body);
        post({ type: 'checkpoint', id: message.id, answer }, answer.tMs === null ? [] : [answer.image.data.buffer]);
      } catch (e) {
        post({ type: 'checkpoint', id: message.id, answer: { error: e instanceof Error ? e.message : String(e) } });
      }
      break;
  }
});
