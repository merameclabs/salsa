// The old page's test hook's types (`window.__salsaTest`, once web/src/test-hook.ts), which the app's
// hook (`window.__salsaAppTest`, web/tests/test-hook.ts, which the tests put in the page) answers
// for each session element, and the e2e tests read it with: app-helpers.ts's `hookOf(page, which)`.
// The old page is gone; its hook's shape stays the tests' contract with the app's.

import type { DesktopPlayerView } from '../../packages/client/src/player/records-engine.ts';

import type { CanvasRgb, ReplayOptions, ReplayResult, Snapshot } from '../../packages/client/src/display/protocol.ts';
import type { DesktopKey, DesktopPresent, DesktopStats } from '../../packages/client/src/stats.ts';
import type { AppearanceState, ModesState, NoticeState, PointerSent, WatchersState } from '../../packages/client/src/net/protocol.ts';
import type { ClipboardStats } from '../../packages/client/src/clipboard.ts';
import type { DesktopAudio } from '../../packages/client/src/audio/page.ts';

// The desktop's counters live with the desktop view in the client package.
export type { DesktopKey, DesktopPresent, DesktopStats } from '../../packages/client/src/stats.ts';

/** The browser's screen, in the shape of the gateway's dev snapshot endpoint. */
export interface TerminalSnapshot {
  epoch: number;
  cols: number;
  rows: number;
  cursor: { x: number; y: number; visible: boolean };
  alt_screen: boolean;
  /** The visible rows, each right-trimmed. */
  lines: string[];
}

export interface SalsaTestHook {
  /** The visible rows, each right-trimmed, joined with `\n`. */
  terminalText(): string;
  terminalSize(): { cols: number; rows: number };
  terminalSnapshot(): TerminalSnapshot;
  /** The scrollback's lines, oldest first, each right-trimmed. */
  scrollbackLines(): string[];
  /** Closes the socket as if the network dropped; the client resumes. With `fresh`, the
   * page drops its passthrough state first, and resumes without `display_seq`. */
  dropConnection(fresh?: boolean): void;
  /** Overrides the document's visibility; `null` follows it again. `graceMs` replaces
   * the 60 s grace before away until the next call. It drives the same lifecycle as a real
   * `visibilitychange`. */
  setVisibility(state: 'visible' | 'hidden' | null, options?: { graceMs?: number }): void;
  /** Loses the compositor's WebGL context (`WEBGL_lose_context`), and restores it 200 ms later,
   * through the page's real handlers. */
  loseGl(): void;
  /** Runs the V decoder's `error` path with a `QuotaExceededError`, as Chromium's reclamation
   * does, and closes the decoder. */
  reclaimDecoder(): void;
  stats(): DiffStats;
  /** Makes the next diff write throw, as if the emulator crashed. */
  failNextWrite(): void;
  /** The default colours last applied from `Diff.colors` (foreground, background, cursor), or
   * the theme's. */
  colors(): [number, number, number];
  /** A cell of the emulator's active screen, with colours as 0xRRGGBB; null outside it. */
  cell(col: number, row: number): CellView | null;
  /** Typeahead's state. */
  typeahead(): TypeaheadView;
  /** T3 timings of the last 1000 predicted keys. */
  t3(): { keys: T3Key[] };
  /** The terminal's last 1000 paints, oldest first: each animation frame that drew
   * the terminal after a diff was written into it. */
  terminalPaints(): TerminalPaint[];
  /** The theme and cell size (device pixels) the page reports to the gateway. */
  appearance(): AppearanceState;
  /** The last `Modes`. */
  modes(): ModesState;
  /** Every notice so far, oldest first. */
  notices(): NoticeState[];
  /** The page CSS-pixel centre of a cell (0-based), for `page.mouse`. */
  cellCenter(col: number, row: number): { x: number; y: number };
  /** The text selected in the terminal (ghostty-web's own selection). */
  selection(): string;
  /** What the page's proof-of-possession private key is, never the key itself. */
  popKey(): Promise<PopKeyView>;
  /** The recordings player's visible rows, each right-trimmed, joined with `\n`. */
  playerText(): string;
  /** The player's position, in milliseconds of the recording. */
  playerPosition(): number;
  /** The desktop player's view, or null off it. */
  desktopPlayer(): DesktopPlayerView | null;
  /** The live session's gaps (`Diff.gap`), oldest first. */
  gaps(): { first: number; count: number }[];
  /** Scrolls the terminal so the k-th newest gap marker line (0 the newest) is visible: its
   * viewport row, and the texts of the lines just above and below it; null when the buffer holds
   * fewer markers. */
  revealGapMarker(k: number): { row: number; above: string; below: string } | null;
  /** The desktop's surface: the SHA-256 (hex) of its RGB bytes, rows top to bottom,
   * without alpha, and its size; null without one. */
  desktopSnapshot(): Promise<Snapshot>;
  /** What the canvas shows: its RGB bytes, rows top to bottom, base64; null before
   * anything was drawn. Over V, `desktopSnapshot` hashes these. */
  desktopRgb(): Promise<CanvasRgb>;
  desktopStats(): DesktopStats;
  /** The last 1000 presents; `at` is `performance.timeOrigin + performance.now()`. `refine`: a V
   * frame that refines the picture before it (false over rects). */
  desktopPresents(): DesktopPresent[];
  /** The attachment's newest `Watchers` (`count`, `numbers`, `names`, `roles`, `you`),
   * null before one. */
  watchers(): Omit<WatchersState, 'withAttachment'> | null;
  /** The last 1000 keys sent, timed as presents are: a `KeySym`'s keysym, or an RDP desktop's
   * `Scancode`, the other null. */
  desktopKeys(): DesktopKey[];
  /** The last 1000 `Pointer`s sent: each one's number, whether it went as a datagram or
   * on the stream, its buttons and wheel, and when, timed as keys are. */
  desktopPointer(): { sent: PointerSent[] };
  /** The desktop's sound: what the page asked for and heard, how the
   * worklet plays it, the last `AudioDelay`, the gain, and the last 100 onsets' times. */
  desktopAudio(): DesktopAudio;
  /** Makes the net worker discard every n-th channel-7 datagram it receives, first; 0 stops it. */
  dropAudioDatagrams(n: number): void;
  /** A surface pixel's centre, in page CSS px (for `page.mouse`). */
  desktopPoint(x: number, y: number): { x: number; y: number };
  /** A new epoch's surface, as the display worker tells it, before any picture of it. */
  desktopSurface(width: number, height: number): void;
  /** The desktop size the page's last open asked for (`Open.size`): an rdp target's;
   * null for any other target, and before an open. */
  desktopRequested(): [number, number] | null;
  /** The desktop's size and scale: whether the page owns the size, the
   * display factor and the ratio now, the box's bounding size in CSS px, the shown canvas's
   * device-pixel size (null before a present), the `Open`'s request (null but for an rdp open),
   * and the last 100 `Resize`s sent, timed as keys are. */
  desktopResize(): DesktopResizeView;
  /** A desktop's clipboard: texts sent, texts received, writes to the local clipboard
   * that worked, how many of them went through a copy chord's promise, writes the browser
   * refused, and whether the toast shows. Never a text. */
  desktopClipboard(): ClipboardStats;
  /** The desktop's keyboard: the key mode, the layout the last `Open` sent (null for
   * none), the detected layout, the setting, the Cmd remap, the last 100 `Sync`s sent, whether
   * the session panel is in full screen, and its keyboard lock. */
  desktopKeyboard(): DesktopKeyboard;
  /** What the page found at load: the WASM codecs compiled and instantiated, a WebGL2
   * context, WebCodecs' H.264, the Progressive pool's size, and WebGL's renderer. Desktop mode is
   * all three. */
  desktopMode(): DesktopMode;
  /** The drawn cursor and pointer lock (design §9): where the page draws the cursor, in desktop
   * pixels (null while it doesn't), whether the pointer is locked, and the shown canvas's CSS
   * cursor. */
  desktopCursor(): { drawn: { x: number; y: number } | null; locked: boolean; css: string | null };
  /** Shows a cursor shape as channel 4's `CursorShape` would, its RGBA as numbers. */
  setDesktopCursor(shape: { width: number; height: number; hot_x: number; hot_y: number; pixels: number[] }): void;
  /** Feeds a `.swpd` file (base64) to the display worker as an attachment of its own, on a page
   * with no desktop session attached; it reaches no server. The composite's RGB SHA-256 after
   * each `FrameEnd`, in order, and the reason if a rule broke. With `{lastRgb: true}`,
   * also the last composite's RGB bytes, base64 (`lastRgb`), for a PSNR against salsa frame's. */
  replayDisplay(swpd: string, options?: ReplayOptions): Promise<ReplayResult>;
}

/** The test hook's `desktopMode()`. */
export interface DesktopMode {
  wasm: boolean;
  webgl2: boolean;
  h264: boolean;
  pool: number;
  renderer: string | null;
}

/** `desktopKeyboard()`'s answer. */
export interface DesktopKeyboard {
  mode: 'keysym' | 'scancode';
  layout: string | null;
  detected: string | null;
  setting: string;
  cmdCtrl: boolean;
  syncs: number[];
  fullscreen: boolean;
  lock: 'keyboard' | 'fullscreen' | null;
}

/** `desktopResize()`. */
export interface DesktopResizeView {
  owner: boolean;
  k: number;
  dpr: number;
  box: [number, number];
  canvas_device: [number, number] | null;
  /** The factor the canvas shows at: `k`'s, or more when the desktop is fitted. */
  shown: number;
  open: { width: number; height: number; scale: number } | null;
  sent: { width: number; height: number; scale: number; at: number }[];
}

/** A description of a private key. `exportError` is the `DOMException` name of trying to export
 * it as PKCS#8 (empty if that worked). */
export interface PopKeyView {
  extractable: boolean;
  algorithm: string;
  namedCurve: string;
  usages: string[];
  exportError: string;
}

/** The diffs applied to the current emulator, and how often it was replaced after a crash. */
export interface DiffStats {
  diffs: number;
  bytes: number;
  lastSeq: number;
  resyncs: number;
}

/** One emulator cell, as ghostty-web reports it. */
export interface CellView {
  text: string;
  /** 2 for wide, 0 for the spacer tail, 1 otherwise. */
  width: number;
  fg: number;
  bg: number;
  /** ghostty-web's `CellFlags`. */
  flags: number;
  link: boolean;
}

export interface TypeaheadView {
  enabled: boolean;
  underline: boolean;
  /** null before the first sample. */
  srtt_ms: number | null;
  epoch: number;
  confirmed_epoch: number;
  /** No prediction can be made: an unpredicted key or paste isn't acknowledged yet. */
  waiting: boolean;
  predictions: { col: number; row: number; text: string; seq: number; epoch: number; shown: boolean }[];
  /** `shown` counts predictions ever drawn. */
  stats: { made: number; shown: number; confirmed: number; mispredicted: number; dropped: number };
}

/** A key's timings, each `performance.now()` (the keydown's `timeStamp` for `key_ms`): a predicted
 * key's, or the echo of one sent without a number (on a short round trip), which has no `seq`. */
export interface T3Key {
  seq?: number;
  key_ms: number;
  /** The overlay drew its prediction. */
  shown_ms?: number;
  /** Animation frames that began between the key and `shown_ms`. */
  frames?: number;
  /** The first animation-frame callback after `shown_ms`. */
  frame_ms?: number;
  /** The diff after which its cell shows its text was written into the emulator. */
  echo_ms?: number;
  /** The first animation-frame callback after `echo_ms`: the one that painted it. A diff read
   * from the worker's ring in a frame's callback is applied before that callback ends. */
  echo_frame_ms?: number;
}

/** An animation frame that drew the terminal (T4 from the click). */
export interface TerminalPaint {
  /** The frame's callback, as `performance.timeOrigin + performance.now()`. */
  at: number;
  /** A cell of the screen it drew wasn't blank. */
  non_blank: boolean;
}
