// A desktop's recording: the desktop player's engine. It plays the records its host's source
// answers in the display worker of the player's own desktop session.
//
// - **States:** `idle`, `loading`; `ready` once the summary has come, at position 0 with nothing
//   drawn; `playing`, `paused`, `seeking` and `ended`; `error`.
// - **Reading ahead:** the body is read only while the player holds less than 2 s of recording,
//   and less than 16 MiB, beyond the position. Passed records are dropped, but for the timeline
//   and the newest cursor shape and pointer position.
// - **Pace**: each animation frame hands the worker the display records the position
//   has passed, in one `play`, then a `drain`; nothing more goes until it has drained, so the
//   worker sets the pace, and at a speed it can't decode playback runs slower than asked.
// - **Seek**: ahead within the current stream's epoch it goes on; otherwise, once the
//   seek has rested 200 ms, the request is aborted and made again with `fromMs`, and the worker's
//   attachment starts again. Either way, presenting goes off, the display records go in batches
//   to the newest `FrameEnd` at or before the target (each drained before the next), and
//   presenting comes back on with `presentNow`.
// - **The pointer** is drawn over the desktop as the live page draws a watched agent's, scaled as
//   the shown canvas is (its zoom, fitted or 100%), and takes no events. A hidden page pauses a playing player.
// - **Sound** plays at up to 8×, time-stretched above 1× (audio/replay.ts), its `AudioContext` made
//   in the Play click. Above 8× it is silent, and the view's `audio.state` is `fast`.
// - **Display checkpoints**, when its host gives a source
//   of them: a seek asks for the newest checkpoint at or before its target at once, and shows it
//   over the desktop while the records from the epoch before the target are decoded, when it is
//   nearer the target than the picture shown (a seek back, or one past it), for a seek that asks
//   again or goes more than 5 s ahead; the decoded picture
//   takes its place when the seek is over. The display worker reads and draws each, off the page's
//   thread, with the zstd decoder it has for the display stream (the page carries none). Answers
//   are kept (`CheckpointCache`), for the seek bar's thumbnails too (`picture`).
// - **What the agent's screens greyed**
//   is painted over in the edge's grey, over the desktop
//   and a seek's checkpoint: the fields an agent's `type_secret` typed into from their
//   `secret_typed` event, and what each screen greyed (`secret_blanks`: the fields where they
//   moved, a terminal's echo where it scrolled) until the next (blanks.ts), as they are at the
//   position: a seek takes the marks up to its target, also those after the last frame it feeds.
// - **The agent's marks** are drawn over the desktop as the watching
//   tab drew them, from their `mark` event to their end (agent-marks.ts), as they are at the
//   position, a seek's too.
// - It reads nothing but the Responses its sources answer.

import { DECODE_AHEAD_US, ReplaySound, type ReplaySoundView, SOUND_SPEED_MAX } from '../audio/replay.ts';
import { Marked } from './agent-marks.ts';
import { Blanked, type Field, paintBlanks } from './blanks.ts';
import { CheckpointCache, CheckpointError, type CheckpointPicture, type NoCheckpoint } from './checkpoint.ts';
import type { FromDisplay, ToDisplay } from '../display/protocol.ts';
import { middle } from '../desktop-size.ts';
import { DisplayTally } from '../display/tally.ts';
import { paintPointer, remotePointerBox } from '../pointer.ts';
import { HEAD, Kind, type RecordEntry, RecordsError, RecordsReader, type Summary } from '../records.ts';
import type { Egress, Marks } from '../swp/index.ts';
import { type Engine, type EngineHost, PlayerError, type PlayerSpeed, type PlayerState, SPEEDS, type TimelineEntry } from './engine.ts';
import {
  type Capabilities,
  type PointerState,
  framedOnly,
  noPointer,
  playFeed,
  pointerAfter,
  pointerAt,
  pointerShown,
  seekFeed,
  unsupported,
  seekGoesOn,
} from './playback.ts';

/** Reading ahead stops at this much recording beyond the position, or these many bytes. */
const AHEAD_US = 2_000_000;
const AHEAD_BYTES = 16 * 1024 * 1024;
/** A seek that asks again waits until the seeking has rested this long. */
const SEEK_REST_MS = 200;
/** A seek ahead within the stream shows a display checkpoint when it goes further than this. */
const SHOT_AHEAD_MS = 5_000;

/** What the engine draws on and talks to: a display worker, its canvases, and the sound. */
export interface DesktopSurface {
  toDisplay(message: ToDisplay, transfer?: Transferable[]): void;
  /** What the page can draw, once known. */
  capabilities(): Promise<Capabilities>;
  /** In the Play click, a user gesture: the sound's context and worklet, when the page can play,
   * whose port comes to `soundPort`. */
  gesture(): void;
  /** The box the desktop shows in. */
  readonly box: HTMLElement;
  readonly canvas2d: HTMLCanvasElement;
  readonly gl: HTMLCanvasElement;
  readonly pointer: HTMLCanvasElement;
  /** Where a seek's display checkpoint shows, over the desktop; none, none show. */
  readonly checkpoint?: HTMLCanvasElement;
  /** Where the fields a `type_secret` typed into are greyed, over the desktop and the
   * checkpoint. */
  readonly blanks?: HTMLCanvasElement;
  /** Draws the agent's marks over the desktop, or none. */
  marks?(marks: Marks | null): void;
}

/** What the test hook's `desktopPlayer()` answers. */
export interface DesktopPlayerView {
  state: PlayerState;
  position_ms: number;
  duration_ms: number;
  requests: number[];
  fed: number;
  presents: number;
  pointer: { x: number; y: number; shape: [number, number] | null; shown: boolean } | null;
  audio: ReplaySoundView;
  timeline: number;
  /** The display checkpoints asked for (each `at_ms`), how many a seek showed, and the one shown
   * now (its `t_ms`), if any. */
  checkpoints: { requests: number[]; shown: number; showing: number | null };
  /** The fields greyed now, in screen pixels. */
  blanked: Field[];
  /** The ids of the agent's marks shown now. */
  marks: number[];
}

/** What the worker reported of the player's attachment, and the recorded cursor shape. */
export type PlayerDisplayStats = ReturnType<DisplayTally['stats']> & {
  surface: [number, number] | null;
  cursor: { width: number; height: number; hot_x: number; hot_y: number } | null;
};

/** One records request: its body's reader, and what it has read. */
interface Stream {
  abort: AbortController;
  body: ReadableStreamDefaultReader<Uint8Array>;
  reader: RecordsReader;
  summary: Summary;
  /** A read is in progress. */
  reading: Promise<void> | null;
}

/** A summary's timeline item as the player's entry. */
function entryOf(item: Summary['timeline'][number]): TimelineEntry {
  return item.kind === 'call'
    ? { tMs: item.t_ms, kind: 'call', call: item.call, tool: item.tool, status: item.status, text: null }
    : { tMs: item.t_ms, kind: 'mark', call: null, tool: null, status: null, text: item.text };
}

export class RecordsEngine implements Engine {
  readonly #surface: DesktopSurface;
  readonly #host: EngineHost;
  readonly #read: (fromMs: number, signal: AbortSignal) => Promise<Response>;
  readonly #id: string;
  #caps: Capabilities | null = null;
  #summary: Summary | null = null;
  #stream: Stream | null = null;
  /** The sound plays the `audio` records from here (µs): the last seek's target. */
  #soundFrom_us = 0;
  /** Records read and not yet passed, in order, and their bytes. */
  #queue: RecordEntry[] = [];
  #queued = 0;
  /** Inside a lost stretch, as the records handed over left it. */
  #lost = false;
  #pointer: PointerState = noPointer();
  #pointerDrawn: PointerState['shape'] | undefined = undefined;
  /** The fields a `type_secret` typed into, as the records passed leave them. */
  readonly #blanked = new Blanked();
  /** The agent's marks, as the records passed leave them. */
  readonly #marked = new Marked();
  /** Where playback is, in ms of the recording. */
  #position = 0;
  #speed: PlayerSpeed = 1;
  /** While playing: the position and the clock when it was there. */
  #anchor = { position: 0, wall: 0 };
  #frame: number | null = null;
  /** A `drain` in flight: nothing more goes until it answers. */
  #drains = 0;
  #draining: { id: number; resolve: () => void } | null = null;
  /** The worker's playing was blocked by a drain at the last tick. */
  #blocked = false;
  /** The newest seek target, waiting or in progress, and whether playing resumes after it. */
  #seekTarget: number | null = null;
  #seeking = false;
  #resume = false;
  #restTimer: ReturnType<typeof setTimeout> | undefined;
  /** For the test hook. */
  #requests: number[] = [];
  #fed = 0;
  #presents = 0;
  /** The desktop's size, as the worker reports it. */
  #size: [number, number] | null = null;
  /** The worker's other reports, for the test hook's `desktopStats()`. */
  readonly #tally = new DisplayTally();
  /** The sound, while playing at up to 8×. */
  readonly #sound = new ReplaySound();
  /** The box or a canvas resized (a zoom, a window): the pointer and a checkpoint are drawn at the
   * new scale. */
  readonly #resize = new ResizeObserver(() => {
    this.#drawPointer();
    this.#drawBlanks();
    this.#placeShot();
  });
  /** The display checkpoints' source, if the host gave one, and what it answered. */
  readonly #checkpoint: ((atMs: number, signal: AbortSignal) => Promise<Response>) | null;
  readonly #shots = new CheckpointCache(4);
  /** A seek's checkpoint is being asked for or drawn. */
  #shotBusy = false;
  #shotRequests: number[] = [];
  #shotsShown = 0;
  /** The checkpoints the display worker is reading, by the id it answers with. */
  #reads = 0;
  readonly #reading = new Map<number, { resolve: (answer: CheckpointPicture | NoCheckpoint) => void; reject: (e: CheckpointError) => void }>();
  /** The checkpoint shown over the desktop, if any. */
  #showing: CheckpointPicture | null = null;
  #disposed = false;

  constructor(
    surface: DesktopSurface,
    host: EngineHost,
    id: string,
    read: (fromMs: number, signal: AbortSignal) => Promise<Response>,
    checkpoint: ((atMs: number, signal: AbortSignal) => Promise<Response>) | null = null,
  ) {
    this.#surface = surface;
    this.#host = host;
    this.#id = id;
    this.#read = read;
    this.#checkpoint = checkpoint;
    surface.pointer.hidden = true;
    if (surface.checkpoint !== undefined) surface.checkpoint.hidden = true;
    if (surface.blanks !== undefined) surface.blanks.hidden = true;
    for (const el of [surface.box, surface.canvas2d, surface.gl]) this.#resize.observe(el);
  }

  /** Reads the records' summary: `ready`, or `error`. */
  async load(): Promise<void> {
    this.#host.state('loading');
    try {
      this.#caps = await this.#surface.capabilities();
      const stream = await this.#open();
      if (this.#disposed) return void this.#drop(stream);
      const s = stream.summary;
      if (s.kind !== 'desktop') {
        stream.abort.abort();
        throw new PlayerError('not_desktop', `recording ${this.#id} is a ${s.kind} session's, not a desktop's`);
      }
      this.#summary = s;
      this.#begin(stream);
      this.#host.timeline(s.timeline.map(entryOf), s.truncated);
      this.#host.state('ready');
      this.#host.time();
      this.#pump();
    } catch (e) {
      this.#fail(e);
    }
  }

  get position(): number {
    return this.#position;
  }

  get duration(): number {
    return this.#summary?.duration_ms ?? 0;
  }

  get presented(): number {
    return this.#presents;
  }

  screenText(): null {
    return null;
  }

  /** The test hook's `desktopPlayer()`. */
  view(): DesktopPlayerView {
    const p = this.#pointer;
    return {
      state: this.#host.current(),
      position_ms: Math.round(this.#position),
      duration_ms: this.duration,
      requests: [...this.#requests],
      fed: this.#fed,
      presents: this.#presents,
      pointer:
        p.at === null
          ? null
          : { x: p.at.x, y: p.at.y, shape: p.shape === null ? null : [p.shape.width, p.shape.height], shown: pointerShown(p) },
      audio: this.#sound.view(),
      timeline: this.#summary?.timeline.length ?? 0,
      checkpoints: { requests: [...this.#shotRequests], shown: this.#shotsShown, showing: this.#showing?.tMs ?? null },
      blanked: this.#blanked.fields.map((f) => ({ ...f })),
      marks: this.#marked.marks?.ids ?? [],
    };
  }

  /** The display checkpoint at `ms`, the newest at or before it: kept, or asked for. `null` when
   * the host gave no source of them. Rejects when the source does, or its answer is broken. */
  async picture(ms: number, signal: AbortSignal): Promise<CheckpointPicture | NoCheckpoint | null> {
    const source = this.#checkpoint;
    if (source === null) return null;
    const at = Math.max(0, Math.round(ms));
    const kept = this.#shots.get(at);
    if (kept !== undefined) return kept;
    this.#shotRequests.push(at);
    const body = new Uint8Array(await (await source(at, signal)).arrayBuffer());
    const got = await new Promise<CheckpointPicture | NoCheckpoint>((resolve, reject) => {
      const id = ++this.#reads;
      this.#reading.set(id, { resolve, reject });
      this.#surface.toDisplay({ type: 'checkpoint', id, body }, [body.buffer]);
    });
    this.#shots.keep(got);
    return got;
  }

  /** The test hook's `desktopStats()` of a recording. */
  stats(): PlayerDisplayStats {
    const c = this.#pointer.shape;
    return {
      ...this.#tally.stats(),
      surface: this.#size === null ? null : [...this.#size],
      cursor: c === null ? null : { width: c.width, height: c.height, hot_x: c.hot_x, hot_y: c.hot_y },
    };
  }

  // --- The worker's answers ------------------------------------------------------------------------

  /** A display worker's message: whether the engine took it. */
  take(m: FromDisplay): boolean {
    switch (m.type) {
      case 'present':
        this.#presents += 1;
        this.#tally.present(m.refine, m.key);
        this.#drawPointer();
        this.#drawBlanks();
        return true;
      case 'egress':
        this.#egress(m.egress, m.gl);
        return true;
      case 'jpeg':
        this.#tally.jpeg += 1;
        return true;
      case 'surface':
        this.#size = [m.width, m.height];
        this.#drawBlanks();
        return true;
      case 'drained':
        if (this.#draining?.id === m.id) {
          const { resolve } = this.#draining;
          this.#draining = null;
          resolve();
        }
        return true;
      case 'invalid':
        if (this.#host.current() !== 'error') this.#fail(new PlayerError('bad_display', m.reason));
        return true;
      case 'lost':
        if (this.#host.current() !== 'error') this.#fail(new PlayerError('display_lost', 'the page lost its picture'));
        return true;
      case 'epoch':
        this.#tally.setEpoch(m.epoch);
        return true;
      case 'video':
        this.#tally.video(m.stream);
        return true;
      case 'passthrough':
        this.#tally.passthrough(m.stats);
        return true;
      case 'checkpoint': {
        const read = this.#reading.get(m.id);
        this.#reading.delete(m.id);
        if ('error' in m.answer) read?.reject(new CheckpointError(m.answer.error));
        else read?.resolve(m.answer);
        return true;
      }
      default:
        return false;
    }
  }

  /** The attachment's pictures come over `egress`, on the WebGL canvas when `gl`: its canvas
   * shows. */
  #egress(egress: Egress, gl: boolean): void {
    this.#tally.setEgress(egress);
    this.#surface.gl.hidden = !gl;
    this.#surface.canvas2d.hidden = gl;
    this.#drawPointer();
  }

  /** The sound worklet's port, once made in the Play click. */
  soundPort(port: MessagePort): void {
    this.#sound.port(port);
    this.#syncSound();
  }

  /** The page was hidden: a playing player pauses. */
  hidden(): void {
    const state = this.#host.current();
    if (state === 'playing') this.pause();
    else if (state === 'seeking') this.#resume = false;
  }

  // --- Controls ---------------------------------------------------------------------------------------

  play(): void {
    const s = this.#host.current();
    if (s === 'idle' || s === 'loading' || s === 'error' || s === 'playing') return;
    this.#surface.gesture();
    if (s === 'seeking') {
      this.#resume = true;
      return;
    }
    if (s === 'ended') {
      this.#resume = true;
      this.seek(0);
      return;
    }
    this.#anchor = { position: this.#position, wall: performance.now() };
    this.#setState('playing');
    this.#schedule();
  }

  pause(): void {
    const s = this.#host.current();
    if (s === 'seeking') {
      this.#resume = false;
      return;
    }
    if (s !== 'playing') return;
    this.#cancel();
    this.#setState('paused');
    this.#host.time();
  }

  get speed(): PlayerSpeed {
    return this.#speed;
  }

  set speed(speed: PlayerSpeed) {
    if (!SPEEDS.includes(speed)) return;
    if (this.#host.current() === 'playing') this.#anchor = { position: this.#position, wall: performance.now() };
    this.#speed = speed;
    this.#syncSound();
  }

  /** Seeks to `ms`. */
  seek(ms: number): void {
    const s = this.#host.current();
    const summary = this.#summary;
    if (summary === null || s === 'idle' || s === 'loading' || s === 'error') return;
    const target = Math.max(0, Math.min(summary.duration_ms, Math.round(ms)));
    if (s !== 'seeking') this.#resume = this.#resume || s === 'playing';
    this.#cancel();
    this.#seekTarget = target;
    this.#setState('seeking');
    if (!this.#seeking) void this.#seekLoop();
    // A checkpoint for a seek that asks again, or goes far ahead: one a step ahead decodes at once.
    const current = this.#stream?.summary ?? summary;
    if (!seekGoesOn(this.#position, target, current.start_ms, current.epochs_ms) || target - this.#position > SHOT_AHEAD_MS) {
      void this.#showShot();
    }
  }

  dispose(): void {
    this.#disposed = true;
    this.#cancel();
    clearTimeout(this.#restTimer);
    this.#seekTarget = null;
    this.#stream?.abort.abort();
    void this.#stream?.body.cancel().catch(() => {});
    this.#stream = null;
    this.#draining?.resolve();
    this.#draining = null;
    for (const read of this.#reading.values()) read.reject(new CheckpointError('the player was closed'));
    this.#reading.clear();
    this.#sound.end();
    this.#resize.disconnect();
    this.#hideShot();
  }

  // --- Reading ------------------------------------------------------------------------------------------

  /** Makes a records request: its summary. */
  async #open(fromMs = 0): Promise<Stream> {
    const abort = new AbortController();
    this.#requests.push(fromMs);
    const response = await this.#read(fromMs, abort.signal);
    if (response.body === null) throw new PlayerError('internal', 'the records have no body');
    const stream: Stream = {
      abort,
      body: response.body.getReader(),
      reader: new RecordsReader(),
      summary: null as unknown as Summary,
      reading: null,
    };
    try {
      while (stream.reader.summary === null) {
        if (!(await this.#readOnce(stream))) {
          stream.reader.finish();
        }
      }
    } catch (e) {
      // Not yet `#stream`, so nothing else would end the request.
      this.#drop(stream);
      throw e;
    }
    stream.summary = stream.reader.summary;
    return stream;
  }

  /** Ends a request that isn't to be read (further). */
  #drop(stream: Stream): void {
    stream.abort.abort();
    void stream.body.cancel().catch(() => {});
  }

  /** Makes `stream` the one read, and the worker's attachment starts again. */
  #begin(stream: Stream): void {
    this.#stream = stream;
    this.#take(stream);
    this.#surface.toDisplay({ type: 'playBegin' });
    this.#tally.begin();
    this.#fed = 0;
  }

  /** Reads one chunk: false at the body's end. */
  async #readOnce(stream: Stream): Promise<boolean> {
    let chunk: ReadableStreamReadResult<Uint8Array>;
    try {
      chunk = await stream.body.read();
    } catch (e) {
      if (stream.abort.signal.aborted) return false;
      throw new PlayerError('network', String(e));
    }
    if (chunk.done) return false;
    stream.reader.push(chunk.value);
    return true;
  }

  /** Moves what the reader parsed onto the queue. */
  #take(stream: Stream): void {
    if (stream !== this.#stream) return;
    for (const r of stream.reader.take()) {
      this.#queue.push(r);
      this.#queued += r.payload.length + HEAD;
    }
  }

  /** How far ahead reading may go, in µs of recording. */
  #aheadOf(): number {
    const at = this.#seekTarget ?? this.#position;
    return at * 1000 + AHEAD_US;
  }

  /** The current body's end marker has been read (or there is no body). */
  #bodyEnded(): boolean {
    return this.#stream?.reader.ended ?? true;
  }

  #wantsMore(): boolean {
    if (this.#bodyEnded()) return false;
    const last = this.#queue.at(-1);
    return this.#queued < AHEAD_BYTES && (last === undefined || last.t_us < this.#aheadOf());
  }

  /** Reads while the player holds less than it may. */
  #pump(): void {
    const stream = this.#stream;
    if (stream === null || stream.reading !== null || !this.#wantsMore()) return;
    stream.reading = (async () => {
      try {
        while (this.#stream === stream && this.#wantsMore()) {
          const more = await this.#readOnce(stream);
          if (this.#stream !== stream) return;
          this.#take(stream);
          if (!more) {
            if (!stream.abort.signal.aborted) stream.reader.finish();
            break;
          }
        }
      } catch (e) {
        if (this.#stream === stream) this.#fail(e);
      } finally {
        stream.reading = null;
        this.#wake();
      }
    })();
  }

  /** Waits until the queue holds a record after `t_us`, or the body has ended. */
  async #holdUntil(t_us: number, stream: Stream): Promise<void> {
    while (this.#stream === stream && !stream.reader.ended) {
      const last = this.#queue.at(-1);
      if (last !== undefined && last.t_us > t_us) return;
      if (this.#queued >= AHEAD_BYTES) return;
      this.#pump();
      const reading = stream.reading;
      if (reading === null) return;
      await reading;
    }
  }

  // --- Handing over ---------------------------------------------------------------------------------------

  /** Hands the worker display payloads, then a `drain`. */
  #hand(payloads: Uint8Array[]): Promise<void> {
    if (payloads.some(framedOnly)) {
      throw new PlayerError(
        'unsupported',
        "this recording's desktop drew with codecs only Salsa's server draws (an RDP host's bitmaps, surface bits or RemoteFX): only its video shows it",
      );
    }
    const caps = this.#caps;
    if (caps !== null && !(caps.webgl2 && caps.wasm && caps.h264)) {
      for (const p of payloads) {
        if (unsupported(p, caps)) {
          throw new PlayerError(
            'unsupported',
            "this browser can't decode this recording's display (it needs WebGL2, the WASM codecs and WebCodecs H.264)",
          );
        }
      }
    }
    // Nothing handed over: no drain to wait for.
    if (payloads.length === 0) return Promise.resolve();
    const id = ++this.#drains;
    this.#fed += payloads.length;
    this.#surface.toDisplay(
      { type: 'play', payloads },
      payloads.map((p) => p.buffer),
    );
    return new Promise((resolve) => {
      this.#draining = { id, resolve };
      this.#surface.toDisplay({ type: 'drain', id });
    });
  }

  /** An `audio` record the sound plays: one at or after the last seek's target. A seek leaves
   * the records after its last `FrameEnd` queued, the audio before the target among them, and
   * that sound was skipped with the picture: played after the jump, it would be out of step. */
  #heard(r: RecordEntry): boolean {
    return r.kind === Kind.audio && r.t_us >= this.#soundFrom_us;
  }

  /** The records passed: off the queue, their pointer records and blanks applied. */
  #pass(count: number): void {
    const passed = this.#queue.splice(0, count);
    for (const r of passed) {
      this.#queued -= r.payload.length + HEAD;
      this.#pointer = pointerAfter(this.#pointer, r);
      if (this.#heard(r) && this.#sound.playing) {
        // The clock time the position passed it, at the speed.
        this.#sound.passed(r, performance.now() - (this.#position - r.t_us / 1000) / this.#speed);
      }
    }
    if (this.#blanked.pass(passed)) this.#drawBlanks();
    if (this.#marked.pass(passed)) this.#drawMarks();
  }

  // --- Playing --------------------------------------------------------------------------------------------

  #schedule(): void {
    this.#frame ??= requestAnimationFrame(() => this.#tick());
  }

  #cancel(): void {
    if (this.#frame !== null) cancelAnimationFrame(this.#frame);
    this.#frame = null;
  }

  /** Something the tick may wait for came: a read, or a drain. */
  #wake(): void {
    if (this.#host.current() === 'playing' && !this.#disposed) this.#schedule();
  }

  #tick(): void {
    this.#frame = null;
    if (this.#host.current() !== 'playing' || this.#disposed) return;
    const summary = this.#summary!;
    if (this.#draining !== null) {
      // The worker sets the pace: nothing goes until the batch has drained, and its drain wakes
      // the tick.
      this.#blocked = true;
      return;
    }
    if (this.#blocked) {
      // It couldn't keep up: playback goes on from where it is, slower than asked.
      this.#blocked = false;
      this.#anchor = { position: this.#position, wall: performance.now() };
    }
    let target = Math.min(summary.duration_ms, this.#anchor.position + (performance.now() - this.#anchor.wall) * this.#speed);
    const ended = this.#bodyEnded();
    if (!ended) {
      // Only as far as what has been read.
      const last = this.#queue.at(-1);
      const readTo = last === undefined ? this.#position : last.t_us / 1000;
      if (readTo < target) {
        target = Math.max(this.#position, readTo);
        this.#anchor = { position: target, wall: performance.now() };
      }
    }
    // At the end, every record goes: `duration_ms` is the newest record's time rounded down.
    const atEnd = ended && target >= summary.duration_ms;
    const feed = playFeed(this.#queue, atEnd ? Number.MAX_SAFE_INTEGER : target * 1000, this.#lost);
    this.#lost = feed.lost;
    if (this.#sound.playing) {
      // The sound is decoded ahead of the position, as far ahead in time at any speed.
      const ahead = target * 1000 + DECODE_AHEAD_US * this.#speed;
      for (const r of this.#queue) {
        if (r.t_us > ahead) break;
        if (this.#heard(r)) this.#sound.ahead(r);
      }
    }
    this.#position = target;
    this.#pass(feed.taken);
    try {
      void this.#hand(feed.payloads).then(() => this.#wake());
    } catch (e) {
      this.#fail(e);
      return;
    }
    this.#pump();
    this.#drawPointer();
    if (ended && this.#queue.length === 0 && target >= summary.duration_ms) {
      this.#position = summary.duration_ms;
      this.#setState('ended');
      this.#host.time();
      return;
    }
    this.#host.time();
    this.#schedule();
  }

  // --- Seeking ----------------------------------------------------------------------------------------------

  async #seekLoop(): Promise<void> {
    this.#seeking = true;
    try {
      while (this.#seekTarget !== null && this.#host.current() === 'seeking') {
        const target = this.#seekTarget;
        const summary = this.#stream?.summary ?? this.#summary!;
        if (!seekGoesOn(this.#position, target, summary.start_ms, summary.epochs_ms)) {
          // Asks again, once the seeking has rested.
          await new Promise<void>((resolve) => {
            clearTimeout(this.#restTimer);
            this.#restTimer = setTimeout(resolve, SEEK_REST_MS);
          });
          if (this.#seekTarget !== target) continue;
          await this.#reopen(target);
          if (this.#seekTarget !== target) continue;
        }
        await this.#fastForward(target);
        if (this.#seekTarget !== target) continue;
        this.#seekTarget = null;
      }
    } catch (e) {
      this.#fail(e);
    } finally {
      this.#seeking = false;
    }
    if (this.#host.current() !== 'seeking' || this.#disposed) return;
    this.#surface.toDisplay({ type: 'presenting', on: true });
    this.#surface.toDisplay({ type: 'presentNow' });
    this.#hideShot();
    this.#drawPointer();
    if (this.#resume) {
      this.#resume = false;
      this.#anchor = { position: this.#position, wall: performance.now() };
      this.#setState('playing');
      this.#schedule();
    } else {
      this.#setState(this.#position >= this.duration && this.#atEnd() ? 'ended' : 'paused');
    }
    this.#host.time();
  }

  #atEnd(): boolean {
    return this.#queue.length === 0 && this.#bodyEnded();
  }

  /** A new request from `fromMs`, and the worker's attachment starts again. */
  async #reopen(fromMs: number): Promise<void> {
    const old = this.#stream;
    this.#stream = null;
    old?.abort.abort();
    void old?.body.cancel().catch(() => {});
    this.#queue = [];
    this.#queued = 0;
    this.#lost = false;
    this.#pointer = noPointer();
    this.#blanked.clear();
    this.#drawBlanks();
    this.#marked.clear();
    this.#drawMarks();
    // A drain of the old attachment's answers in order; it isn't waited for.
    this.#draining?.resolve();
    this.#draining = null;
    const stream = await this.#open(fromMs);
    // Closed meanwhile: `dispose()` had no stream to end, and nothing starts again.
    if (this.#disposed) return void this.#drop(stream);
    this.#begin(stream);
    this.#position = 0;
  }

  /** Feeds the display records to the newest `FrameEnd` at or before `target`, in batches, with
   * presenting off; the pointer at `target`. */
  async #fastForward(target: number): Promise<void> {
    const stream = this.#stream;
    if (stream === null) return;
    this.#surface.toDisplay({ type: 'presenting', on: false });
    const t_us = target * 1000;
    for (;;) {
      await this.#holdUntil(t_us, stream);
      if (this.#seekTarget !== target || this.#stream !== stream) return;
      const feed = seekFeed(this.#queue, t_us, this.#lost);
      this.#lost = feed.lost;
      this.#pass(feed.taken);
      if (feed.frame_us !== null) this.#position = feed.frame_us / 1000;
      this.#host.time();
      await this.#hand(feed.payloads);
      // Nothing more at or before T can be fed until more is read, and nothing more was.
      if (feed.taken === 0) break;
    }
    // The records after the last FrameEnd wait for playback; the pointer, the fields blanked and
    // the agent's marks are those at T, and the sound before T is skipped with the picture.
    this.#pointer = pointerAt(this.#queue, t_us, this.#pointer);
    if (this.#blanked.ahead(this.#queue, t_us)) this.#drawBlanks();
    if (this.#marked.ahead(this.#queue, t_us)) this.#drawMarks();
    this.#position = target;
    this.#soundFrom_us = t_us;
  }

  // --- Display checkpoints -------------------------------------------------------------------------------

  /** While seeking, the checkpoint at the newest target, over the desktop, when it is nearer the
   * target than the picture shown. One is asked for at a time; a target that moved meanwhile is
   * asked for next. A source that fails shows none. */
  async #showShot(): Promise<void> {
    const canvas = this.#surface.checkpoint;
    if (this.#checkpoint === null || canvas === undefined || this.#shotBusy) return;
    this.#shotBusy = true;
    try {
      while (this.#host.current() === 'seeking' && this.#seekTarget !== null && !this.#disposed) {
        const target = this.#seekTarget;
        const from = this.#position;
        const got = await this.picture(target, new AbortController().signal);
        if (this.#seekTarget !== target) continue;
        if (this.#host.current() !== 'seeking' || this.#disposed || got === null || got.tMs === null) break;
        // Nearer than what is shown: a seek back, or past the checkpoint.
        if (target < from || got.tMs > from) this.#drawShot(got);
        break;
      }
    } catch {
      // No checkpoint shows; the seek goes on.
    } finally {
      this.#shotBusy = false;
    }
  }

  #drawShot(shot: CheckpointPicture): void {
    const canvas = this.#surface.checkpoint;
    if (canvas === undefined) return;
    if (this.#showing !== shot) {
      canvas.width = shot.image.width;
      canvas.height = shot.image.height;
      canvas.getContext('2d')?.putImageData(new ImageData(shot.image.data, shot.image.width, shot.image.height), 0, 0);
      this.#shotsShown += 1;
    }
    this.#showing = shot;
    canvas.dataset['tMs'] = String(shot.tMs);
    canvas.hidden = false;
    this.#placeShot();
  }

  #hideShot(): void {
    const canvas = this.#surface.checkpoint;
    this.#showing = null;
    if (canvas !== undefined) canvas.hidden = true;
  }

  /** The checkpoint over the shown canvas, at its size; before any picture, or over one of another
   * size, fitted into the box and in its middle, as the desktop is. */
  #placeShot(): void {
    const canvas = this.#surface.checkpoint;
    const shot = this.#showing;
    if (canvas === undefined || shot === null) return;
    const s = this.#surface;
    const shown = s.gl.hidden ? s.canvas2d : s.gl;
    let { offsetLeft: left, offsetTop: top, offsetWidth: width, offsetHeight: height } = shown;
    // The canvas's own size is the picture's it last showed.
    const same = shown.width === shot.image.width && shown.height === shot.image.height;
    if (!same || width === 0 || height === 0 || shown.hidden) {
      const k = Math.min(1, s.box.clientWidth / shot.image.width, s.box.clientHeight / shot.image.height) || 1;
      [width, height] = [shot.image.width * k, shot.image.height * k];
      [left, top] = middle([s.box.clientWidth, s.box.clientHeight], width, height, devicePixelRatio);
    }
    canvas.style.left = `${left}px`;
    canvas.style.top = `${top}px`;
    canvas.style.width = `${width}px`;
    canvas.style.height = `${height}px`;
  }

  // --- Drawing ----------------------------------------------------------------------------------------------

  /** The pointer over the desktop: its shape's hotspot at the position, scaled with the box. */
  #drawPointer(): void {
    const p = this.#pointer;
    const el = this.#surface.pointer;
    if (!pointerShown(p) || p.at === null) {
      el.hidden = true;
      return;
    }
    const box = remotePointerBox(p.shape, p.at.x, p.at.y);
    if (this.#pointerDrawn !== p.shape) {
      this.#pointerDrawn = p.shape;
      paintPointer(el, p.shape, box);
    }
    // The shown canvas's scale: its CSS width (the zoom's, set from the surface's size as each
    // frame is presented) over the surface's.
    const s = this.#surface;
    const canvas = s.gl.hidden ? s.canvas2d : s.gl;
    const width = this.#size?.[0] ?? 0;
    const k = width > 0 && canvas.offsetWidth > 0 ? canvas.offsetWidth / width : 1;
    el.style.width = `${box.width * k}px`;
    el.style.height = `${box.height * k}px`;
    el.style.left = `${canvas.offsetLeft + box.left * k}px`;
    el.style.top = `${canvas.offsetTop + box.top * k}px`;
    el.hidden = false;
  }

  /** The fields greyed over the desktop, in its pixels, scaled and placed as the shown canvas. */
  #drawBlanks(): void {
    const el = this.#surface.blanks;
    if (el === undefined) return;
    const fields = this.#blanked.fields;
    const size = this.#size;
    if (fields.length === 0 || size === null) {
      el.hidden = true;
      return;
    }
    paintBlanks(el, fields, size[0], size[1]);
    const s = this.#surface;
    const canvas = s.gl.hidden ? s.canvas2d : s.gl;
    const k = canvas.offsetWidth > 0 ? canvas.offsetWidth / size[0] : 1;
    el.style.left = `${canvas.offsetLeft}px`;
    el.style.top = `${canvas.offsetTop}px`;
    el.style.width = `${size[0] * k}px`;
    el.style.height = `${size[1] * k}px`;
    el.hidden = false;
  }

  /** The agent's marks over the desktop: the view places them over the shown canvas. */
  #drawMarks(): void {
    this.#surface.marks?.(this.#marked.marks);
  }

  #fail(e: unknown): void {
    if (this.#disposed) return;
    this.#cancel();
    this.#seekTarget = null;
    this.#stream?.abort.abort();
    this.#hideShot();
    const failure = e instanceof RecordsError ? new PlayerError('invalid_recording', `${e.code}: ${e.message}`) : e;
    this.#host.fail(failure);
    this.#syncSound();
  }

  #setState(state: Parameters<EngineHost['state']>[0]): void {
    this.#host.state(state);
    this.#syncSound();
  }

  /** The sound plays while playing, at up to 8×, and stops otherwise. */
  #syncSound(): void {
    this.#sound.speed = this.#speed;
    if (this.#host.current() === 'playing' && this.#speed <= SOUND_SPEED_MAX) this.#sound.begin(this.#speed);
    else this.#sound.end();
  }
}
