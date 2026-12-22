// `RecordingPlayer`: a recording played in an element, from
// the bytes its host's source answers, as sessions take their tickets from a `TicketSource`. The
// package names no URL: the host's source reads the recording (Salsa's app through `@salsa/api`'s
// `recordingCast` and `recordingRecords`).
//
// - **Engines:** a terminal's and an agent's recording through its cast (`format: 'cast'`), in a
//   terminal of its own on the client's WebAssembly; a desktop's through its records (`format:
//   'records'`, `fromMs` 0 at first and a seek's when it asks again), in a display worker and
//   canvases of its own, which no connection shares. Salsa's old page passes its own desktop
//   session through the internal entry. The engines are the old page's players, moved.
// - **No controls, no words:** the host draws them, from the state, position, duration and
//   timeline the player exposes and the events it sends.
// - **Zoom**: a desktop's recording shows at its
//   `zoom`, as a live desktop does (`DesktopSession.zoom`): `fit` (the default) scaled down to fit
//   the container whole, never up; `100%` one CSS pixel a desktop pixel, scrolling in it. It fits
//   the container's box, so the container has a height of its own (`<salsa-player>`'s has).
// - **Errors** (`state` `error`): a source that rejects with an error that has a string `code`
//   keeps it (an `ApiError` its code and detail), else `internal`; a records body that breaks its
//   format is `invalid_recording`; a kind the summary contradicts is `not_desktop`.
// - **Display checkpoints**: a desktop's player asks a
//   source that says it answers them (`source.checkpoints`) for them (`format: 'checkpoint'`,
//   `atMs`): a seek shows the newest at or before its target at once, over the desktop, until the
//   records draw its exact picture, and `thumbnail()` answers one for a host's seek bar. A source
//   made before them answers only casts and records, and is asked for none.
// - **Typed secrets**: a desktop's player greys the
//   fields an agent's `type_secret` typed into, from the recording's marks (blanks.ts).
// - **Events:** `state` at each change; `time` while playing at most four a second, and after each
//   seek; `timeline` once a desktop's summary has come.

import { type AssetUrls, assetUrls, compiledWasm } from '../assets.ts';
import { canPlay } from '../audio/page.ts';
import { DesktopSession, type DesktopZoom } from '../desktop-session.ts';
import type { Terminal } from '../ghostty.ts';
import { INTERNAL, type ErrorDetail } from '../session.ts';
import { CastEngine } from './cast-engine.ts';
import { type Engine, type EngineHost, SPEEDS, errorDetail } from './engine.ts';
import type { CheckpointPicture, NoCheckpoint } from './checkpoint.ts';
import { type DesktopSurface, RecordsEngine } from './records-engine.ts';
import type { PlayerSpeed, PlayerState, RecordingKind, TimelineEntry } from './types.ts';
import type { TerminalTheme } from '../terminal-theme.ts';
import type { Marks } from '../swp/index.ts';
import { themeValues } from '../theme.ts';

export type { PlayerSpeed, PlayerState, RecordingKind, TimelineEntry } from './types.ts';
export type { CheckpointPicture, NoCheckpoint, Rgba } from './checkpoint.ts';

/** What a player asks its source for: a terminal's or an agent's cast, a desktop's records from a
 * time (0 at first; a seek's when it asks again), or, with `checkpoints`, a desktop's display
 * checkpoint at a time (Salsa's `recording_checkpoint` with `at_ms`). */
export type RecordingRequest =
  | { readonly recording: string; readonly format: 'cast' }
  | { readonly recording: string; readonly format: 'records'; readonly fromMs: number }
  | { readonly recording: string; readonly format: 'checkpoint'; readonly atMs: number };

/** Answers a recording's bytes: a 2xx `Response` whose body the player reads, or rejects. One that
 * answers a desktop's display checkpoints (`format: 'checkpoint'`) says so with `checkpoints:
 * true`, and a desktop's player then asks it for them; a source made before them answers only
 * casts and records, and is asked for none. */
export type RecordingSource = ((request: RecordingRequest, signal: AbortSignal) => Promise<Response>) & {
  readonly checkpoints?: boolean;
};

export interface PlayerStateDetail {
  readonly state: PlayerState;
  readonly error: ErrorDetail | null;
}
export interface PlayerTimeDetail {
  /** ms */
  readonly position: number;
  /** ms */
  readonly duration: number;
}
export interface PlayerTimelineDetail {
  readonly entries: readonly TimelineEntry[];
  readonly truncated: boolean;
}
export interface PlayerEventMap {
  state: CustomEvent<PlayerStateDetail>;
  time: CustomEvent<PlayerTimeDetail>;
  timeline: CustomEvent<PlayerTimelineDetail>;
}

export interface PlayerOptions {
  readonly recording: string;
  readonly kind: RecordingKind;
  readonly source: RecordingSource;
  /** The client's assets' base URL, as a session's. */
  readonly assets?: string;
  /** A terminal's or an agent's recording's colours, as a terminal session's. */
  readonly theme?: TerminalTheme;
  /** A desktop's recording's zoom: `fit` (the default) or `100%`, as `zoom`. */
  readonly zoom?: DesktopZoom;
}

/** @internal Salsa's old page's: its hashed assets, and its own desktop session and boxes. */
export interface PlayerInternals {
  readonly assets?: AssetUrls;
  readonly desktop?: { readonly session: DesktopSession; readonly box: HTMLElement; readonly pointer: HTMLCanvasElement };
}

/** `time` events while playing: at most this often. */
const TIME_EVERY_MS = 250;
const KINDS: readonly RecordingKind[] = ['terminal', 'agent', 'desktop'];

/** A recording, played in `container`. */
export class RecordingPlayer extends EventTarget {
  readonly #engine: Engine;
  readonly #records: RecordsEngine | null;
  /** The desktop session this player made, which it disposes. */
  readonly #own: DesktopSession | null = null;
  /** The desktop session that draws a desktop's recording: its own, or the old page's. */
  readonly #session: DesktopSession | null = null;
  readonly #box: HTMLElement;
  #zoom: DesktopZoom;
  #state: PlayerState = 'idle';
  #error: ErrorDetail | null = null;
  #timeline: readonly TimelineEntry[] = [];
  #truncated = false;
  #lastTime = 0;
  #disposed = false;

  constructor(container: HTMLElement, options: PlayerOptions) {
    super();
    if (!(container instanceof HTMLElement)) throw new TypeError('a player needs a container element');
    if (typeof options?.recording !== 'string' || options.recording === '') throw new TypeError('a player needs options.recording');
    if (!KINDS.includes(options.kind)) throw new TypeError('options.kind is terminal, agent or desktop');
    if (options.zoom !== undefined && options.zoom !== 'fit' && options.zoom !== '100%') throw new RangeError('options.zoom is fit or 100%');
    this.#zoom = options.zoom ?? 'fit';
    if (typeof options.source !== 'function') throw new TypeError('a player needs options.source, a function');
    const internals = (options as { [INTERNAL]?: PlayerInternals })[INTERNAL];
    const assets = internals?.assets ?? assetUrls(options.assets);
    const { recording, source } = options;
    const host: EngineHost = {
      current: () => this.#state,
      state: (state) => this.#setState(state, null),
      time: () => this.#time(),
      fail: (e) => this.#setState('error', errorDetail(e)),
      timeline: (entries, truncated) => {
        this.#timeline = entries;
        this.#truncated = truncated;
        this.dispatchEvent(new CustomEvent('timeline', { detail: { entries, truncated } }));
      },
    };
    // Its own drawing goes in a box of its own; the old page's desktop session draws in its boxes.
    this.#box = document.createElement('div');
    this.#box.style.position = 'relative';
    if (options.kind !== 'desktop' || internals?.desktop === undefined) container.append(this.#box);
    if (options.kind !== 'desktop') {
      this.#records = null;
      this.#engine = new CastEngine(
        this.#box,
        host,
        () => compiledWasm(assets.ghosttyWasm),
        (signal) => source({ recording, format: 'cast' }, signal),
        themeValues(options.theme),
      );
      return;
    }
    // A desktop: the old page's own session, or one of this player's that never connects.
    let surface: DesktopSurface;
    let session: DesktopSession;
    if (internals?.desktop !== undefined) {
      ({ session } = internals.desktop);
      const { canvas, gl } = session.canvases;
      surface = { ...desktopCalls(session), box: internals.desktop.box, canvas2d: canvas, gl, pointer: internals.desktop.pointer };
    } else {
      // The desktop fits the container's box, and scrolls in it at 100% (`zoom`).
      this.#box.style.height = '100%';
      this.#box.style.overflow = 'auto';
      session = new DesktopSession(this.#box, {
        tickets: () => Promise.reject(new Error('a recording player connects nowhere')),
        [INTERNAL]: { assets, offline: true },
      } as never);
      this.#own = session;
      const { canvas, gl, input } = session.canvases;
      // Nothing is typed into a recording.
      input.remove();
      // A seek's display checkpoint, over the desktop and under the pointer.
      const checkpoint = document.createElement('canvas');
      checkpoint.setAttribute('part', 'checkpoint');
      checkpoint.dataset['testid'] = 'player-checkpoint';
      checkpoint.style.position = 'absolute';
      checkpoint.style.pointerEvents = 'none';
      this.#box.append(checkpoint);
      // The fields an agent's type_secret typed into, greyed over both.
      const blanks = document.createElement('canvas');
      blanks.setAttribute('part', 'blanks');
      blanks.dataset['testid'] = 'player-blanks';
      blanks.style.position = 'absolute';
      blanks.style.pointerEvents = 'none';
      this.#box.append(blanks);
      const pointer = document.createElement('canvas');
      pointer.setAttribute('part', 'pointer');
      pointer.style.position = 'absolute';
      pointer.style.pointerEvents = 'none';
      this.#box.append(pointer);
      // The agent's marks, drawn by the view as a watched desktop's.
      const marks = (m: Marks | null) => session.view.marks(m);
      surface = { ...desktopCalls(session), box: this.#box, canvas2d: canvas, gl, pointer, checkpoint, blanks, marks };
      void canPlay().then((can) => {
        session.audio.asked = can;
      });
    }
    const engine = new RecordsEngine(
      surface,
      host,
      recording,
      (fromMs, signal) => source({ recording, format: 'records', fromMs }, signal),
      source.checkpoints === true ? (atMs, signal) => source({ recording, format: 'checkpoint', atMs }, signal) : null,
    );
    this.#records = engine;
    this.#engine = engine;
    this.#session = session;
    session.audioPost = (m) => {
      if (m.type === 'audioPort') engine.soundPort(m.port);
    };
    // The engine takes the worker's size and frames; the view sizes the canvas from them at the
    // zoom, as a live desktop's, before the engine draws the pointer over it.
    const view = this.#own === null ? null : session.view;
    const take = (m: Parameters<typeof engine.take>[0]): boolean => {
      if (view !== null) {
        if (m.type === 'surface') view.surface(m.width, m.height);
        else if (m.type === 'egress') view.egress(m.egress, m.gl);
        else if (m.type === 'present') view.present(m.frame, m.at, m.refine, m.key);
      }
      return engine.take(m);
    };
    session.player = { take, hidden: () => engine.hidden(), stats: () => engine.stats() };
    if (options.zoom !== undefined) session.zoom = options.zoom;
  }

  /** Reads the cast, or the records' summary: `ready` at 0, or `error`. */
  load(): Promise<void> {
    if (this.#disposed || this.#state !== 'idle') return Promise.resolve();
    return this.#engine.load();
  }

  /** Plays from the position. In a user gesture, a desktop's sound starts at 1×. */
  play(): void {
    if (!this.#disposed) this.#engine.play();
  }

  pause(): void {
    if (!this.#disposed) this.#engine.pause();
  }

  /** Shows the recording at `ms`; playing goes on playing from there. */
  seek(ms: number): void {
    if (this.#disposed || !Number.isFinite(ms)) return;
    this.#engine.seek(ms);
  }

  get speed(): PlayerSpeed {
    return this.#engine.speed;
  }

  /** 1, 2, 4, 8 or 16; any other is a `RangeError`. A desktop's sound plays at 1× only. */
  set speed(speed: PlayerSpeed) {
    if (!SPEEDS.includes(speed)) throw new RangeError(`speed is 1, 2, 4, 8 or 16, not ${String(speed)}`);
    this.#engine.speed = speed;
  }

  /**
   * A desktop's recording's zoom: `fit` (the default) shows it scaled down to fit the container
   * whole, never scaled up; `100%` one CSS pixel a desktop pixel, scrolling in the container. Live;
   * a terminal's or an agent's recording keeps it and is drawn as it is. Another value is a
   * `RangeError`.
   */
  get zoom(): DesktopZoom {
    return this.#zoom;
  }

  set zoom(zoom: DesktopZoom) {
    if (zoom !== 'fit' && zoom !== '100%') throw new RangeError(`zoom is fit or 100%, not ${JSON.stringify(zoom)}`);
    this.#zoom = zoom;
    if (this.#session !== null && !this.#disposed) this.#session.zoom = zoom;
  }

  get state(): PlayerState {
    return this.#state;
  }

  get error(): ErrorDetail | null {
    return this.#error;
  }

  /** ms */
  get position(): number {
    return this.#engine.position;
  }

  /** ms */
  get duration(): number {
    return this.#engine.duration;
  }

  get timeline(): readonly TimelineEntry[] {
    return this.#timeline;
  }

  get truncated(): boolean {
    return this.#truncated;
  }

  /** A desktop's frames drawn since `load()`; 0 for a terminal. */
  get presented(): number {
    return this.#engine.presented;
  }

  /** Draws a terminal's or an agent's recording in `theme` from now on, as the option `theme`;
   * a desktop's takes none. */
  setTheme(theme?: TerminalTheme): void {
    if (this.#engine instanceof CastEngine) this.#engine.setTheme(themeValues(theme));
  }

  /**
   * A desktop's display checkpoint at `ms`, the newest at or before it, for a seek bar's thumbnail:
   * its time (`tMs`, null when there is none yet) and its picture (`image`, RGBA). Answers are kept,
   * so one checkpoint is asked for once. `null` when the source answers none (`checkpoints`), or
   * for a terminal's or an agent's recording; rejects when the source does.
   */
  thumbnail(ms: number, signal: AbortSignal = new AbortController().signal): Promise<CheckpointPicture | NoCheckpoint | null> {
    if (this.#disposed || this.#records === null || !Number.isFinite(ms)) return Promise.resolve(null);
    return this.#records.picture(ms, signal);
  }

  /** A terminal's or an agent's visible lines; null for a desktop. */
  screenText(): readonly string[] | null {
    return this.#engine.screenText();
  }

  /** Stops, and removes what the player drew. */
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#engine.dispose();
    this.#own?.dispose();
    this.#box.remove();
  }

  /** @internal The desktop engine, for Salsa's test hooks (the old page's and the app's). */
  get records(): RecordsEngine | null {
    return this.#records;
  }

  /** @internal The desktop session that draws a desktop's recording (null for a terminal's), for
   * the app's test hook: its snapshot, its sound and its lifecycle. */
  get desktopSession(): DesktopSession | null {
    return this.#session;
  }

  /** @internal The terminal a terminal's or an agent's recording is drawn in (null for a
   * desktop's, or before `load()`), for the app's test hook: its selection. */
  get terminal(): Terminal | null {
    return this.#engine instanceof CastEngine ? this.#engine.terminal : null;
  }

  override addEventListener<K extends keyof PlayerEventMap>(
    type: K,
    listener: (this: RecordingPlayer, ev: PlayerEventMap[K]) => unknown,
    options?: boolean | AddEventListenerOptions,
  ): void;
  override addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
  override addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void {
    super.addEventListener(type, listener, options);
  }

  override removeEventListener<K extends keyof PlayerEventMap>(
    type: K,
    listener: (this: RecordingPlayer, ev: PlayerEventMap[K]) => unknown,
    options?: boolean | EventListenerOptions,
  ): void;
  override removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
  override removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void {
    super.removeEventListener(type, listener, options);
  }

  #setState(state: PlayerState, error: ErrorDetail | null): void {
    if (this.#disposed || (this.#state === state && error === null)) return;
    this.#state = state;
    this.#error = error;
    this.dispatchEvent(new CustomEvent('state', { detail: { state, error } }));
    // A change of state is a time worth telling: a seek's end, a pause, the end.
    if (state !== 'playing') this.#time(true);
  }

  /** `time`: while playing, at most four a second; otherwise at once. */
  #time(now = this.#state !== 'playing'): void {
    if (this.#disposed) return;
    const at = performance.now();
    if (!now && at - this.#lastTime < TIME_EVERY_MS) return;
    this.#lastTime = at;
    this.dispatchEvent(new CustomEvent('time', { detail: { position: this.position, duration: this.duration } }));
  }
}

/** A desktop session's calls a desktop engine makes. */
function desktopCalls(session: DesktopSession): Pick<DesktopSurface, 'toDisplay' | 'capabilities' | 'gesture'> {
  return {
    toDisplay: (message, transfer) => session.toDisplay(message, transfer),
    capabilities: () => session.capabilities(),
    gesture: () => session.audio.ensure(),
  };
}
