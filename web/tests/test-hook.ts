// `window.__salsaAppTest`: the old page's test hook (its `__salsaTest`) for each of the app's
// session elements. A workspace holds several sessions, so a test names the
// one it reads: `of(which)`, where `which` is the element (or anything in its shadow root), its
// panel or anything in it, its session id, or the test id of the element, of its panel
// (`app-panel-NAME`) or of anything in it; with nothing, the one shown. Each session's hook
// answers what the old page's did, read from the element's own session (a `TerminalSession` or a
// `DesktopSession` of @salsa/client, through members the library keeps for its own page), and
// the connection's and the session's state the old page showed in its status bar (`net()`,
// `state()`). The e2e tests' app-helpers.ts types it with the old hook's types.
//
// A recording's player has a hook of its own: `of(which)` where `which` is
// a `<salsa-player>` (or anything in its shadow root) or its test id (`app-player-element`). It
// answers the old page's player members (`playerText()`, `playerPosition()`, `desktopPlayer()`),
// and what the old page's desktop members read of a desktop's recording (`desktopSnapshot()`,
// `desktopRgb()`, `desktopStats()`, `desktopAudio()`, `setVisibility()`), from the desktop session the player
// draws it with (the library's `@internal` `RecordingPlayer.desktopSession`), and a terminal's
// `selection()`, from the terminal it draws it in (`RecordingPlayer.terminal`).
//
// The app doesn't carry it (it was 3.5 kB of every
// person's download). Whatever drives a browser puts it in the page, as
// web/scripts/test-hook-script.ts makes it: a script of its own, with no import, that installs the
// hook once. The e2e tests' app-helpers.ts (`withHook`, which their `hookOf` calls), the harness's
// browser (each page, from its start) and the browser walk (tools/walk/walk) do. Put in
// before the page loads, it keeps each session's notices from their first status; put in later,
// from then on.
//
// It never exposes a secret: no launch code, ticket or key material, and no object of the page's
// (a session, its link, an element) but the element a test hands it. The old page's `popKey()`
// isn't here: an element's session keeps its key pair to itself.
//
// The app uses the library's public entry only, so the few readers of ghostty-web's
// screen the hook needs are here: they read it as the library's screen text does (an empty cell a
// space, a wide character's spacer nothing, a cell's whole grapheme, each row right-trimmed), and
// the moved tests compare what they read with the gateway's own snapshot.

import type { SalsaDesktopElement, SalsaPlayerElement, SalsaTerminalElement } from '@salsa/elements';

/** The connection, as the old page's status bar showed it. */
export interface NetView {
  status: string;
  version: number | null;
  transport: string | null;
}

/** The session's attachment: its state, id and role, a failure's code, and the shell's exit. */
export interface SessionView {
  status: string;
  session: string | null;
  role: string | null;
  error: string | null;
  exitStatus: number | null;
  exitSignal: string | null;
}

/** A session element the document holds, as `sessions()` lists it. */
export interface SessionEntry {
  kind: 'terminal' | 'desktop';
  /** The session's id, once it has one. */
  session: string | null;
  /** Its panel's test id (`app-panel-NAME`), or null outside one. */
  panel: string | null;
  /** It is the one shown (not `hidden`). */
  shown: boolean;
}

// What the hook reads of ghostty-web and of the library's sessions, typed as the hook uses it.

interface Cell {
  codepoint: number;
  grapheme_len: number;
  width: number;
  fg_r: number;
  fg_g: number;
  fg_b: number;
  bg_r: number;
  bg_g: number;
  bg_b: number;
  flags: number;
  hyperlink_id: number;
}

interface Wasm {
  update(): void;
  getViewport(): Cell[];
  getLine(row: number): Cell[] | null;
  getGraphemeString(row: number, col: number): string;
  getScrollbackLength(): number;
  getScrollbackLine(offset: number): Cell[] | null;
  getScrollbackGraphemeString(offset: number, col: number): string;
}

interface Term {
  wasmTerm?: Wasm;
  cols: number;
  rows: number;
  buffer: { active: { cursorX: number; cursorY: number; type: string } };
  getMode(mode: number): boolean;
  getSelection(): string;
  renderer?: { getMetrics(): { width: number; height: number } };
  scrollToLine(line: number): void;
  getViewportY(): number;
}

interface Prediction {
  col: number;
  row: number;
  text: string;
  seq: number;
  epoch: number;
}

interface TerminalInsides {
  term: Term | null;
  epoch: number;
  diffStats: { diffs: number; bytes: number; lastSeq: number; resyncs: number };
  failNextWrite(): void;
  colors: readonly number[];
  typeahead: {
    enabled: boolean;
    underline: boolean;
    srttMs: number | null;
    epoch: number;
    confirmedEpoch: number;
    waiting: boolean;
    predictions: readonly Prediction[];
    isShown(p: Prediction): boolean;
    stats: Record<string, number>;
  };
  t3Keys: readonly object[];
  paints: readonly object[];
  appearance: object | null;
  modes: object;
  gaps: readonly object[];
  canvas(): HTMLCanvasElement | null;
}

interface DesktopInsides {
  view: {
    stats(): object;
    presents: readonly object[];
    keysSent: readonly object[];
    point(x: number, y: number): { x: number; y: number };
    surface(width: number, height: number): void;
    canvasDevice(): [number, number] | null;
    readonly factorShown: number;
    mode: string;
    syncsSent: readonly number[];
    cursor(shape: { width: number; height: number; hot_x: number; hot_y: number; pixels: Uint8Array }): void;
    drawnCursorAt(): { x: number; y: number } | null;
    readonly pointerLocked: boolean;
  };
  lifecycle: { state: string; override(state: string | null, graceMs?: number): void };
  lostSent: number;
  presentingTaken: object | null;
  pointersSent: readonly object[];
  audio: { hook(transport: string | null): object };
  transport: string | null;
  requestedDesktop: readonly number[] | null;
  resizer: { owns: boolean };
  cssSized: boolean;
  fullscreenLock: string | null;
  cmdCtrl: boolean;
  openRequest: { width: number; height: number; scale: number } | null;
  resizesSent: readonly object[];
  clipboard: { stats(): object };
  keyboardChoice: { layout: string | null } | null;
  detectedLayout: string | null;
  mode: object;
  toDisplay(message: object): void;
  askDisplay(ask: (id: number) => object, transfer?: Transferable[]): Promise<unknown>;
}

interface SessionInsides {
  link: { post(m: object): void; listen(l: (m: { type: string; notice?: object }) => void): void } | null;
  net: { status: string; version: number | null; transport: string | null } | null;
  state: {
    status: string;
    sessionId?: string;
    role?: string;
    error?: string;
    exitStatus?: number;
    exitSignal?: string;
    watchers?: { numbers: number[]; names: string[]; roles: string[]; withAttachment?: unknown } & Record<string, unknown>;
  } | null;
}

/** What the hook reads of a `<salsa-player>`'s library player (its `@internal` members). */
interface PlayerInsides {
  records: { view(): { state: string } & Record<string, unknown>; stats(): object } | null;
  desktopSession: Partial<DesktopInsides> | null;
  terminal: { getSelection(): string } | null;
}

type Element_ = SalsaTerminalElement | SalsaDesktopElement;
type Insides = SessionInsides & TerminalInsides & DesktopInsides;
type Hook = Readonly<Record<string, (...args: never[]) => unknown>>;

const SELECTOR = 'salsa-terminal, salsa-desktop';
const PLAYER = 'salsa-player';
/** What a terminal reports before it has an appearance: the library's default theme
 * (foreground, background, cursor, then the palette's 16) and cell size. */
const NO_APPEARANCE = {
  theme: [
    0xd4d4d4, 0x1e1e1e, 0xffffff, 0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
    0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
  ],
  cell_px: [9, 18],
};
/** The largest desktop a page asks for, in pixels (the library's). */
const MAX_DESKTOP_AREA = 3840 * 2160;
/** A skipped-lines marker: `--- N lines skipped ---`, or `--- 1 line skipped ---`. */
const MARKER = /^--- ([1-9][0-9]*) (lines?) skipped ---$/;

/** Each session's notices, oldest first, as its worker sent them (with their counts). */
const notices = new WeakMap<object, object[]>();

function insides(el: Element_): Partial<Insides> | null {
  return (el.session as unknown as Partial<Insides> | null) ?? null;
}

/** Starts keeping a session's notices: at its first status, before its worker can send one. */
function watch(el: Element_): void {
  const s = insides(el);
  if (s === null || notices.has(s)) return;
  const list: object[] = [];
  notices.set(s, list);
  s.link?.listen((m) => {
    if (m.type === 'notice' && m.notice !== undefined) list.push({ ...m.notice });
  });
}

/** The session element `which` is, holds, or is in (its shadow root included). */
function inside(which: Element): Element_ | undefined {
  const held = which.querySelector<Element_>(SELECTOR);
  if (held !== null && !which.matches(SELECTOR)) return held;
  for (let n: Node | null = which; n !== null; n = n instanceof ShadowRoot ? n.host : n.parentNode) {
    if (n instanceof Element && n.matches(SELECTOR)) return n as Element_;
  }
  return undefined;
}

function elementOf(which: Element | string | undefined): Element_ {
  const all = [...document.querySelectorAll<Element_>(SELECTOR)];
  let found: Element_ | undefined;
  if (which === undefined) found = all.find((e) => !e.hidden);
  else if (typeof which === 'string') {
    // A session id, or the test id of the element, of its panel or of anything in it.
    const named = document.querySelector(`[data-testid="${CSS.escape(which)}"]`);
    found = all.find((e) => e.status.session === which) ?? (named === null ? undefined : inside(named));
  } else found = inside(which);
  if (found === undefined) throw new Error(`no session element is ${typeof which === 'string' ? which : (which?.localName ?? 'shown')}`);
  return found;
}

function cellText(cell: Cell, grapheme: () => string): string {
  if (cell.grapheme_len > 0) return grapheme();
  return cell.codepoint === 0 ? '' : String.fromCodePoint(cell.codepoint);
}

function lineText(cells: ArrayLike<Cell>, from: number, cols: number, grapheme: (x: number) => string): string {
  let line = '';
  for (let x = 0; x < cols; x++) {
    const cell = cells[from + x];
    if (cell === undefined || cell.width === 0) continue;
    line += cellText(cell, () => grapheme(x)) || ' ';
  }
  return line.replace(/ +$/, '');
}

function visibleLines(t: Term): string[] {
  const wasm = t.wasmTerm;
  if (wasm === undefined) return Array<string>(t.rows).fill('');
  wasm.update();
  const cells = wasm.getViewport();
  const lines: string[] = [];
  for (let y = 0; y < t.rows; y++) lines.push(lineText(cells, y * t.cols, t.cols, (x) => wasm.getGraphemeString(y, x)));
  return lines;
}

function scrollbackLine(wasm: Wasm, offset: number): string {
  const cells = wasm.getScrollbackLine(offset);
  if (cells === null) return '';
  return lineText(cells, 0, cells.length, (x) => wasm.getScrollbackGraphemeString(offset, x));
}

/** The terminal's buffer, scrollback then screen, as `revealGapMarker` reads it. */
function bufferOf(t: Term): { length: number; line(i: number): string } | null {
  const wasm = t.wasmTerm;
  if (wasm === undefined) return null;
  const scrollback = wasm.getScrollbackLength();
  let screen: string[] | null = null;
  return {
    length: scrollback + t.rows,
    line: (i) => {
      if (i < scrollback) return scrollbackLine(wasm, i);
      screen ??= visibleLines(t);
      return screen[i - scrollback] ?? '';
    },
  };
}

function isMarker(text: string): boolean {
  const m = MARKER.exec(text);
  return m !== null && (Number(m[1]) === 1) === (m[2] === 'line');
}

/** The line of the k-th newest skipped-lines marker (0 the newest), or null. */
function markerLine(buffer: { length: number; line(i: number): string }, k: number): number | null {
  let seen = 0;
  for (let i = buffer.length - 1; i >= 0; i--) {
    if (!isMarker(buffer.line(i))) continue;
    if (seen === k) return i;
    seen++;
  }
  return null;
}

const rgb = (r: number, g: number, b: number) => (r << 16) | (g << 8) | b;
const copies = (list: readonly object[] | undefined) => (list ?? []).map((x) => ({ ...x }));

/** `el`'s hook: the old page's members, read at each call. */
function makeHook(el: Element_): Hook {
  const s = () => insides(el);
  const isTerminal = el.localName === 'salsa-terminal';
  const terminal = (): Partial<Insides> | null => (isTerminal ? s() : null);
  const term = (): Insides => {
    const t = terminal();
    if (t === null) throw new Error('not a terminal');
    return t as Insides;
  };
  const desktop = (): Insides => {
    const d = isTerminal ? null : s();
    if (d === null) throw new Error('not a desktop');
    return d as Insides;
  };
  const emulator = (): Term | null => terminal()?.term ?? null;
  return Object.freeze({
    kind: () => (isTerminal ? 'terminal' : 'desktop'),
    net: () => {
      const n = s()?.net ?? null;
      return n === null ? null : { status: n.status, version: n.version, transport: n.transport };
    },
    state: () => {
      const st = s()?.state ?? null;
      if (st === null) return null;
      return {
        status: st.status,
        session: st.sessionId ?? null,
        role: st.role ?? null,
        error: st.error ?? null,
        exitStatus: st.exitStatus ?? null,
        exitSignal: st.exitSignal ?? null,
      };
    },
    // The terminal's.
    terminalText: () => {
      const t = emulator();
      return t === null ? '' : visibleLines(t).join('\n');
    },
    terminalSize: () => {
      const t = emulator();
      return { cols: t?.cols ?? 0, rows: t?.rows ?? 0 };
    },
    terminalSnapshot: () => {
      const t = emulator();
      if (t === null) return { epoch: 0, cols: 0, rows: 0, cursor: { x: 0, y: 0, visible: false }, alt_screen: false, lines: [] };
      const buffer = t.buffer.active;
      let visible = true;
      try {
        visible = t.getMode(25);
      } catch {
        // Not open yet.
      }
      return {
        epoch: terminal()?.epoch ?? 0,
        cols: t.cols,
        rows: t.rows,
        cursor: { x: buffer.cursorX, y: buffer.cursorY, visible },
        alt_screen: buffer.type === 'alternate',
        lines: visibleLines(t),
      };
    },
    scrollbackLines: () => {
      const wasm = emulator()?.wasmTerm;
      if (wasm === undefined) return [];
      const lines: string[] = [];
      for (let n = 0; n < wasm.getScrollbackLength(); n++) lines.push(scrollbackLine(wasm, n));
      return lines;
    },
    stats: () => ({ ...(terminal()?.diffStats ?? { diffs: 0, bytes: 0, lastSeq: 0, resyncs: 0 }) }),
    failNextWrite: () => term().failNextWrite(),
    colors: () => [...term().colors],
    cell: (col: number, row: number) => {
      const wasm = emulator()?.wasmTerm;
      const cell = wasm?.getLine(row)?.[col];
      if (wasm === undefined || cell === undefined) return null;
      return {
        text: cellText(cell, () => wasm.getGraphemeString(row, col)),
        width: cell.width,
        fg: rgb(cell.fg_r, cell.fg_g, cell.fg_b),
        bg: rgb(cell.bg_r, cell.bg_g, cell.bg_b),
        flags: cell.flags,
        link: cell.hyperlink_id !== 0,
      };
    },
    typeahead: () => {
      const t = term().typeahead;
      return {
        enabled: t.enabled,
        underline: t.underline,
        srtt_ms: t.srttMs,
        epoch: t.epoch,
        confirmed_epoch: t.confirmedEpoch,
        waiting: t.waiting,
        predictions: t.predictions.map((p) => ({ col: p.col, row: p.row, text: p.text, seq: p.seq, epoch: p.epoch, shown: t.isShown(p) })),
        stats: { ...t.stats },
      };
    },
    t3: () => ({ keys: copies(terminal()?.t3Keys) }),
    terminalPaints: () => copies(terminal()?.paints),
    appearance: () => JSON.parse(JSON.stringify(terminal()?.appearance ?? NO_APPEARANCE)) as object,
    modes: () => ({ ...term().modes }),
    notices: () => {
      const session = s();
      return copies(session === null ? [] : notices.get(session));
    },
    cellCenter: (col: number, row: number) => {
      const c = terminal()?.canvas?.() ?? null;
      const metrics = emulator()?.renderer?.getMetrics();
      if (c === null || metrics === undefined) return { x: 0, y: 0 };
      const r = c.getBoundingClientRect();
      return { x: r.left + (col + 0.5) * metrics.width, y: r.top + (row + 0.5) * metrics.height };
    },
    selection: () => emulator()?.getSelection() ?? '',
    gaps: () => copies(terminal()?.gaps),
    revealGapMarker: (k: number) => {
      const t = emulator();
      const buffer = t === null ? null : bufferOf(t);
      const line = buffer === null ? null : markerLine(buffer, k);
      if (t === null || buffer === null || line === null) return null;
      const scrollback = buffer.length - t.rows;
      t.scrollToLine(Math.max(0, Math.min(scrollback, scrollback - line + Math.floor(t.rows / 2))));
      return {
        row: line - (scrollback - Math.floor(t.getViewportY())),
        above: line > 0 ? buffer.line(line - 1) : '',
        below: line + 1 < buffer.length ? buffer.line(line + 1) : '',
      };
    },
    // Either's.
    watchers: () => {
      const st = s()?.state;
      const w = st?.watchers;
      if (w === undefined || st?.status !== 'open') return null;
      const { withAttachment: _, ...listed } = w;
      return { ...listed, numbers: [...listed.numbers], names: [...listed.names], roles: [...listed.roles] };
    },
    dropConnection: (fresh?: boolean) => s()?.link?.post({ type: 'drop', fresh: fresh === true }),
    // The desktop's.
    setVisibility: (state: 'visible' | 'hidden' | null, options?: { graceMs?: number }) => {
      if (state !== null && state !== 'visible' && state !== 'hidden') throw new Error(`no visibility ${String(state)}`);
      desktop().lifecycle.override(state, options?.graceMs);
    },
    loseGl: () => desktop().toDisplay({ type: 'loseGl' }),
    reclaimDecoder: () => desktop().toDisplay({ type: 'reclaimDecoder' }),
    desktopSnapshot: () => desktop().askDisplay((id) => ({ type: 'snapshot', id })),
    desktopRgb: () => desktop().askDisplay((id) => ({ type: 'rgb', id })),
    desktopStats: () => {
      const d = desktop();
      return {
        ...d.view.stats(),
        visibility: d.lifecycle.state,
        lost: d.lostSent,
        presentingTaken: d.presentingTaken === null ? null : { ...d.presentingTaken },
      };
    },
    desktopPresents: () => copies(desktop().view.presents),
    desktopKeys: () => copies(desktop().view.keysSent),
    desktopPointer: () => ({ sent: copies(desktop().pointersSent) }),
    desktopAudio: () => {
      const d = desktop();
      return d.audio.hook(d.transport);
    },
    dropAudioDatagrams: (n: number) => s()?.link?.post({ type: 'dropAudioDatagrams', n }),
    desktopPoint: (x: number, y: number) => desktop().view.point(x, y),
    // A new epoch's surface, as the display worker tells it, before any picture of it.
    desktopSurface: (width: number, height: number) => desktop().view.surface(width, height),
    desktopRequested: () => {
      const r = desktop().requestedDesktop;
      return r === null ? null : [...r];
    },
    desktopResize: () => {
      const d = desktop();
      const box = el.shadowRoot!.querySelector<HTMLElement>('.session')!.getBoundingClientRect();
      const dpr = window.devicePixelRatio;
      // A vnc desktop's page asks in CSS pixels.
      const ratio = d.cssSized ? 1 : Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
      const area = Math.floor(box.width * ratio) * Math.floor(box.height * ratio);
      const open = d.openRequest;
      return {
        owner: d.resizer.owns,
        k: ratio * (area > MAX_DESKTOP_AREA ? Math.sqrt(MAX_DESKTOP_AREA / area) : 1),
        dpr,
        box: [box.width, box.height],
        canvas_device: d.view.canvasDevice(),
        shown: d.view.factorShown,
        open: open === null ? null : { width: open.width, height: open.height, scale: open.scale },
        sent: copies(d.resizesSent),
      };
    },
    desktopClipboard: () => desktop().clipboard.stats(),
    desktopKeyboard: () => {
      const d = desktop();
      return {
        mode: d.view.mode,
        layout: d.keyboardChoice?.layout ?? null,
        detected: d.detectedLayout,
        setting: el.getAttribute('keyboard-layout') ?? 'auto',
        cmdCtrl: d.cmdCtrl,
        syncs: [...d.view.syncsSent],
        fullscreen: document.fullscreenElement === el,
        lock: d.fullscreenLock,
      };
    },
    desktopMode: () => ({ ...desktop().mode }),
    // The drawn cursor and pointer lock (design §9): where the cursor is drawn (null while it
    // isn't), whether the pointer is locked, and the canvas's CSS cursor.
    desktopCursor: () => {
      const d = desktop();
      const canvas = el.shadowRoot!.querySelector<HTMLCanvasElement>('canvas[part="screen"]:not([hidden])');
      return { drawn: d.view.drawnCursorAt(), locked: d.view.pointerLocked, css: canvas === null ? null : getComputedStyle(canvas).cursor };
    },
    // A cursor shape as channel 4's CursorShape gives it, RGBA as an array of numbers.
    setDesktopCursor: (shape: { width: number; height: number; hot_x: number; hot_y: number; pixels: number[] }) =>
      desktop().view.cursor({ ...shape, pixels: Uint8Array.from(shape.pixels) }),
    // A `.swpd` file replayed on the display worker, which sends nothing; `lastRgb` also returns the
    // last composite's RGB.
    replayDisplay: (file: string, options?: { readonly lastRgb?: boolean }) => {
      const swpd = Uint8Array.from(atob(file), (c) => c.charCodeAt(0));
      return desktop().askDisplay((id) => ({ type: 'replay', id, swpd, lastRgb: options?.lastRgb === true }), [swpd.buffer]);
    },
  });
}

/** The `<salsa-player>` `which` is or is in (its shadow root included), or that the element of
 * test id `which` is or is in; undefined when it names none. */
function playerOf(which: Element | string | undefined): SalsaPlayerElement | undefined {
  if (which === undefined) return undefined;
  const start = typeof which === 'string' ? document.querySelector(`[data-testid="${CSS.escape(which)}"]`) : which;
  for (let n: Node | null = start; n !== null; n = n instanceof ShadowRoot ? n.host : n.parentNode) {
    if (n instanceof Element && n.matches(PLAYER)) return n as SalsaPlayerElement;
  }
  return undefined;
}

/** A player's hook: the old page's player members, and its desktop members of a desktop's
 * recording, read at each call. */
function makePlayerHook(el: SalsaPlayerElement): Hook {
  const insides = (): PlayerInsides | null => (el.player as unknown as PlayerInsides | null) ?? null;
  const desktop = (): Insides => {
    const d = insides()?.desktopSession ?? null;
    if (d === null) throw new Error('not a desktop recording');
    return d as Insides;
  };
  return Object.freeze({
    kind: () => 'player',
    playerText: () => el.screenText()?.join('\n') ?? '',
    playerPosition: () => el.position,
    // A terminal's or an agent's recording: what is selected in its terminal ('' for nothing).
    selection: () => insides()?.terminal?.getSelection() ?? '',
    // The old page's view: its state never `idle` (`loading` until the player has one).
    desktopPlayer: () => {
      const view = insides()?.records?.view() ?? null;
      return view === null ? null : { ...view, state: el.state === 'idle' ? 'loading' : el.state };
    },
    desktopSnapshot: () => desktop().askDisplay((id) => ({ type: 'snapshot', id })),
    desktopRgb: () => desktop().askDisplay((id) => ({ type: 'rgb', id })),
    desktopStats: () => {
      const d = desktop();
      return {
        ...insides()!.records!.stats(),
        visibility: d.lifecycle.state,
        lost: d.lostSent,
        presentingTaken: d.presentingTaken === null ? null : { ...d.presentingTaken },
      };
    },
    desktopAudio: () => {
      const d = desktop();
      return d.audio.hook(d.transport);
    },
    setVisibility: (state: 'visible' | 'hidden' | null, options?: { graceMs?: number }) => {
      if (state !== null && state !== 'visible' && state !== 'hidden') throw new Error(`no visibility ${String(state)}`);
      desktop().lifecycle.override(state, options?.graceMs);
    },
  });
}

/** Each element's hook, made once for each. */
const hooks = new WeakMap<Element, Hook>();

function hookOf(el: Element_ | SalsaPlayerElement): Hook {
  let hook = hooks.get(el);
  if (hook === undefined) {
    hook = el.localName === PLAYER ? makePlayerHook(el as SalsaPlayerElement) : makeHook(el as Element_);
    hooks.set(el, hook);
  }
  return hook;
}

/** Installs the hook, once. */
export function installTestHook(): void {
  if ('__salsaAppTest' in window) return;
  // A session's first status comes before anything from its worker. Those already open (the hook
  // put in after the page loaded) are watched from now.
  for (const el of document.querySelectorAll<Element_>(SELECTOR)) watch(el);
  document.addEventListener(
    'salsa-status',
    (e) => {
      const el = e.target;
      if (el instanceof Element && el.matches(SELECTOR)) watch(el as Element_);
    },
    true,
  );
  const hook = Object.freeze({
    sessions: (): SessionEntry[] =>
      [...document.querySelectorAll<Element_>(SELECTOR)].map((e) => ({
        kind: e.localName === 'salsa-terminal' ? ('terminal' as const) : ('desktop' as const),
        session: e.status.session,
        panel: e.closest<HTMLElement>('[data-testid^="app-panel-"]')?.dataset['testid'] ?? null,
        shown: !e.hidden,
      })),
    of: (which?: Element | string) => hookOf(playerOf(which) ?? elementOf(which)),
  });
  Object.defineProperty(window, '__salsaAppTest', { value: hook, writable: false, configurable: false });
}
