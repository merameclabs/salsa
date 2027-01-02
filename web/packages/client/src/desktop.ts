// The desktop view: a desktop session's canvas in the session panel, shown
// instead of the terminal while the session's main channel is 16.
//
// - The canvas is made once, at load, and handed to the display worker as an OffscreenCanvas
//   (`transferControlToOffscreen` works once per canvas). This thread decodes no pixels: it sizes
//   the canvas's CSS box to the surface (`image-rendering: pixelated`; the panel scrolls when it is
//   larger), and draws the pointer.
// - The page that owns the desktop's size (it opened an rdp session) shows
//   its canvas at `surface ÷ k` CSS px, k the display factor (desktop-size.ts): one device pixel a
//   desktop pixel when the desktop is the size asked for. Every other page shows one CSS pixel a
//   desktop pixel (k = 1).
// - Zoom: that k is the desktop's 100%. Fitted (the default), a surface larger
//   than its box (the container's, in CSS px) is shown at the larger k that fits it whole, its
//   aspect kept; one that fits shows at 100%, never larger (`shownFactor`). The pointer maps
//   through the canvas's box and the size of the picture in it, so a click lands on the desktop pixel
//   seen under it at either zoom, and while a new size's first picture is still on its way: the box
//   keeps the picture before until then. What is aimed at a place a smaller desktop no longer has
//   isn't sent.
// - The cursor is the host's own shape, as a CSS cursor from a PNG (cursor.ts's `cursorCss`): a
//   `url()` at k = 1, an `image-set()` at k otherwise; the previous blob URL is revoked. No shape
//   (0 × 0) is `none`.
// - The drawn cursor (design §9): a shape over 32 CSS px, or one with inverting pixels (an XOR
//   cursor's), is drawn over the desktop where the pointer is (pointer.ts's `PointerOverlay`), its
//   inverting pixels inverting the desktop's under them, and the CSS cursor is `none`. It hides
//   when the pointer leaves the desktop.
// - Pointer lock (design §9): in a full screen the session entered for it (`pointerLock(true)`), a
//   click on the desktop also locks the pointer. While it is locked the cursor is drawn, at the
//   last position plus the pointer's motion (`movementX`, `movementY`, in desktop pixels, kept on
//   the desktop), and every `Pointer` carries that motion (pointer.ts): an rdp host that takes
//   relative input gets it, any other the drawn cursor's position. Escape (the way out the
//   browser's banner names), the full screen's end, the page losing control, or the desktop hidden
//   unlocks it. Escape is the page's to act on: the full screen's keyboard lock takes every key,
//   Escape too, from the browser, so a press of it under the lock unlocks the pointer and isn't
//   sent, nor its repeats or release. Unlocked, it is the desktop's again.
// - The pointer (pointer.ts): motion coalesced, buttons and wheel notches at once.
// - Keys (keysym.ts), on the desktop's text field once it has focus: a key that maps is pressed
//   with its default prevented; a release sends its press's keysym. When the field or the window
//   loses focus, or the page is hidden, every held key is released, newest first, and a held
//   button.
// - The text field is the desktop's one tab stop: a hidden textarea that
//   takes what key events can't carry (an IME's text, an emoji picker's, a dead key's) and the
//   `paste` event. Focus that lands on the canvas moves to it. Its rules are compose.ts's; its
//   value is emptied after every event that carried text.
// - A keysym goes with the set-1 scancode of its key (scancode.ts), when it has one: a vnc server
//   that takes QEMU's Extended Key Event gets both. Composed text has none.
// - An RDP desktop's keys are keysyms too (translated mode): the adapter finds their
//   keys. In physical mode (keyboard.ts) they are set-1 scancodes from `KeyboardEvent.code`
//   (scancode.ts): RDP's physical keyboard, repeats included, released as keysyms are. Composed
//   text goes as keysyms in both modes.
// - A key whose character needs Shift and came without it (Playwright's `type`, an on-screen
//   keyboard; unshifted.ts) goes in either mode as its keysym between Left Shift's press and
//   release, with no scancode, and its keyup sends nothing.
// - The toolbar's keys are sent here, in the session's mode, after what the user
//   holds is released.
// - The text field's key events pass the `KeyFilter` (keyfilter.ts: AltGr on Windows,
//   Cmd as Ctrl, Mac's missing releases) before the composer; and in a session the page opened
//   and controls (rdp, or vnc: the VNC keyboard extensions), the lock states (keyboard.ts's `LockSync`) go before the first key or
//   pointer event after the field gains focus.
// - A watched agent's pointer: while the page doesn't control the session,
//   after a `CursorPosition`, an overlay shows the session's cursor shape with its hotspot at the
//   position (at the canvas's shown k), or a 12 × 19 arrow with its tip there when there is no
//   shape. It never takes the pointer's events.
// - An agent's marks: marks.ts's layer over the shown canvas, which
//   follows its box at every change of the shown factor or the box.
// - What a watched agent just did: acts.ts's layer, while the page doesn't
//   control the session. Follow along's target glides the agent's pointer there first.

import { DEFAULT_CHORD, type EscapeChord } from './escape.ts';
import type { ClipboardFormats } from './clipboard.ts';
import { type ClipFormat, Composer, type KeyLike, type Pasted } from './compose.ts';
import { LockSync } from './keyboard.ts';
import { KeyFilter, windowsPlatform } from './keyfilter.ts';
import { KeyTracker, keysymOf } from './keysym.ts';
import { SHIFT_L, unshifted } from './unshifted.ts';
import { ScancodeTracker, scancodeOf } from './scancode.ts';
import { cursorCss, cursorKeyword, drawnCursor, invertsPixels } from './cursor.ts';
import { middle, shownFactor } from './desktop-size.ts';
import type { VideoStream } from './display/protocol.ts';
import { DisplayTally } from './display/tally.ts';
import type { Egress, StillReason } from './swp/index.ts';
import type { CursorState, PointerInput } from './net/protocol.ts';
import {
  PointerOverlay,
  PointerSender,
  realClock,
  remotePointerBox,
  surfacePoint,
  swpButtons,
  wheelPixels,
} from './pointer.ts';
import type { DesktopKey, DesktopPresent, DesktopStats } from './stats.ts';
import { MarksLayer } from './marks.ts';
import { ActsLayer } from './acts.ts';
import type { Act, Marks } from './swp/index.ts';

/** How many presents and keys the test hook keeps. */
const KEEP = 1000;

export interface DesktopOutputs {
  pointer(pointer: PointerInput): void;
  /** A keysym, with the set-1 scancode of the key that made it (`KeyboardEvent.code`'s), or
   * null: composed text has none. A vnc server that takes QEMU's Extended Key Event gets both. */
  keysym(keysym: number, down: boolean, code: number | null): void;
  /** A scancode, and the keysym its key means (the tracker's `meant`), or null. */
  scancode(code: number, down: boolean, keysym: number | null): void;
  /** The local clipboard's formats, at a paste: for the target. */
  clipboard(clip: ClipboardFormats): void;
  /** Files copied on this computer, at a paste: whether the page takes them, and the chord's key
   * with them. */
  pasteFiles?(data: DataTransfer): boolean;
  /** A format of the local clipboard is over its limit: it was left out, and the rest sent. */
  clipboardTooLarge(format: ClipFormat): void;
  /** A copy chord went to the desktop: the local clipboard takes its next text. */
  copyChord(): void;
  /** The keyboard left the desktop. */
  left?(): void;
  /** The escape chord: focus leaves the desktop. */
  escape(): void;
  /** Whether the page controls the session: only the controller sends text or clipboard. */
  controlling(): boolean;
  /** The lock states: a `Sync`. */
  sync(locks: number): void;
  /** The escape chord now; the default without it. */
  chord?(): EscapeChord;
}

/** What a desktop's keys send: X keysyms, or (an RDP desktop's physical mode) set-1 scancodes. */
export type KeyMode = 'keysym' | 'scancode';

/** A key the toolbar sends: its keysym, and its scancode for physical mode, 0 when a US keyboard
 * has no such key. */
export type ToolbarKey = readonly [keysym: number, scancode: number];

/** The Paste button's keystroke: Shift+Insert, which pastes in Windows'
 * edit controls and consoles and in X programs. */
export const PASTE_KEYS: readonly ToolbarKey[] = [
  [0xffe1, 0x2a],
  [0xff63, 0xe052],
];

/** How many `Sync`s the test hook keeps. */
const KEEP_SYNCS = 100;

/** Whether the platform's shortcuts use Meta (an Apple platform) or Control. */
export function applePlatform(): boolean {
  return /Mac|iPhone|iPad|iPod/.test(navigator.platform);
}

/** Observes `elements`' device-pixel box with `observer`, or their content box where the browser
 * has no `device-pixel-content-box`: Safari (26) throws a TypeError at the option, which killed
 * every desktop before its open. Returns the box it
 * observes. */
export function observeDevicePixels(
  observer: Pick<ResizeObserver, 'observe'>,
  elements: readonly Element[],
): 'device-pixel-content-box' | 'content-box' {
  try {
    for (const e of elements) observer.observe(e, { box: 'device-pixel-content-box' });
    return 'device-pixel-content-box';
  } catch {
    for (const e of elements) observer.observe(e, { box: 'content-box' });
    return 'content-box';
  }
}

/** An observed box's size in device pixels: the device-pixel box where the browser gives one, its
 * CSS size at `ratio` (rounded) where it doesn't (Safari), or null with neither. */
export function devicePixelSize(
  entry: Pick<ResizeObserverEntry, 'devicePixelContentBoxSize' | 'contentBoxSize'>,
  ratio: number,
): [number, number] | null {
  const exact = entry.devicePixelContentBoxSize?.[0];
  if (exact !== undefined) return [exact.inlineSize, exact.blockSize];
  const css = entry.contentBoxSize?.[0];
  if (css !== undefined) return [Math.round(css.inlineSize * ratio), Math.round(css.blockSize * ratio)];
  return null;
}

export class DesktopView {
  readonly #root: HTMLElement;
  /** The desktop's canvases: the 2D one V and rects draw on, and passthrough's WebGL2
   * one. Only the newest egress's shows; both take the pointer and the CSS cursor. */
  readonly #canvas2d: HTMLCanvasElement;
  readonly #gl: HTMLCanvasElement;
  /** The desktop's text field: where its keys, composed text and pastes arrive. */
  readonly #input: HTMLTextAreaElement;
  readonly #out: DesktopOutputs;
  readonly #pasteFiles: DesktopOutputs['pasteFiles'];
  readonly #composer: Composer;
  readonly #filter: KeyFilter;
  readonly #lockSync: LockSync;
  /** Whether this session's lock states are sent: a session the page opened. */
  #syncOn = false;
  /** And whenever they change: a vnc session's (the VNC keyboard extensions). */
  #syncChanges = false;
  /** Cmd as Ctrl. */
  #cmdCtrl = false;
  readonly #keys = new KeyTracker();
  readonly #scancodes = new ScancodeTracker();
  #keyMode: KeyMode = 'keysym';
  readonly #pointer: PointerSender;
  #surface: [number, number] | null = null;
  /** The size of the picture the canvas shows: the surface's as of the last present, so the size
   * before while a new surface's first picture is on its way. */
  #picture: [number, number] | null = null;
  /** The size the canvas's CSS box holds: a click is mapped by it, by what is seen under it. */
  #laid: [number, number] | null = null;
  /** The size the desktop last had, until its first surface is known (`sizeAhead`). */
  #ahead: [number, number] | null = null;
  #cursor: CursorState | null = null;
  /** Whether the shape has inverting pixels (an XOR cursor's): the page draws it. */
  #inverts = false;
  #cursorUrl: string | null = null;
  /** The CSS cursor last set, so that an unchanged one isn't set again. */
  #cursorShown: string | null = null;
  /** The display factor: desktop pixels per CSS pixel, the owner's; 1 otherwise. */
  #k = 1;
  /** Zoom: whether a surface larger than its box is fitted to it, and the box,
   * in CSS px, once measured. */
  #fit = true;
  #box: [number, number] | null = null;
  /** The factor the canvas, its cursor and the remote pointer show at: `#k`, or more to fit. */
  #shown = 1;
  /** Each canvas's device-pixel content box, from its ResizeObserver. */
  readonly #device = new Map<HTMLCanvasElement, [number, number]>();
  /** Whether the attachment has presented: the `display:` item shows from then. */
  #presented = false;
  /** Counts cursor shapes, so a slow PNG never replaces a newer one. */
  #cursorSeq = 0;
  /** The worker's reports: the epoch, the presents and how the picture comes. */
  readonly #tally = new DisplayTally();
  /** The pictures are on the WebGL canvas (passthrough's layout). */
  #onGl = false;
  readonly presents: DesktopPresent[] = [];
  readonly keysSent: DesktopKey[] = [];
  /** The last `Sync`s sent, oldest first. */
  readonly syncsSent: number[] = [];
  /** The remote pointer, and its last position. */
  readonly #remote: PointerOverlay;
  #remoteAt: { x: number; y: number } | null = null;
  /** The agent's marks over the desktop. */
  readonly #marks: MarksLayer;
  /** What the watched agent just did. */
  readonly #acts: ActsLayer;
  /** The drawn cursor (design §9), and where the page's pointer is on the desktop, while it is. */
  readonly #drawn: PointerOverlay;
  #localAt: { x: number; y: number } | null = null;
  /** Pointer lock: whether a click locks it, whether it is locked, and the motion's fractions of
   * a desktop pixel not yet sent. */
  #lockArmed = false;
  #locked = false;
  /** Escape, pressed to let the lock go, isn't released yet: its repeats and release aren't sent. */
  #escapeHeld = false;
  #rest = { x: 0, y: 0 };
  #controlling = true;
  /** Ends the view's listeners on the window and the document (`dispose()`). */
  readonly #page = new AbortController();

  constructor(
    root: HTMLElement,
    canvas: HTMLCanvasElement,
    gl: HTMLCanvasElement,
    input: HTMLTextAreaElement,
    out: DesktopOutputs,
  ) {
    this.#root = root;
    this.#canvas2d = canvas;
    this.#gl = gl;
    this.#input = input;
    this.#out = out;
    this.#remote = new PointerOverlay(root, 'remote-pointer');
    this.#drawn = new PointerOverlay(root, 'drawn-cursor');
    this.#acts = new ActsLayer(root);
    // An X's focus goes back to the desktop's keyboard input; a recording's player has none: to
    // the next X, else the picture.
    this.#marks = new MarksLayer(root, (next) => {
      if (input.isConnected) this.focus();
      else (next ?? this.#canvas).focus({ preventScroll: true });
    });
    this.#pasteFiles = out.pasteFiles;
    this.#pointer = new PointerSender((p) => out.pointer(p));
    this.#composer = new Composer(
      {
        key: (e, down) => this.#keyEvent(e, down),
        // Composed text is keysyms in either mode, and the controller's alone.
        keysym: (keysym, down) => {
          if (out.controlling()) this.#key(keysym, down, null);
        },
        clipboard: (clip) => {
          if (out.controlling()) out.clipboard(clip);
        },
        clipboardTooLarge: (format) => out.clipboardTooLarge(format),
        copyChord: () => {
          if (out.controlling()) out.copyChord();
        },
        release: () => this.#release(),
        escape: () => out.escape(),
      },
      realClock,
      applePlatform(),
      () => out.chord?.() ?? DEFAULT_CHORD,
    );
    this.#filter = new KeyFilter(
      { keydown: (e) => this.#composer.keydown(e), keyup: (e) => this.#composer.keyup(e) },
      realClock,
      { windows: windowsPlatform(navigator.platform), apple: applePlatform(), cmdCtrl: () => this.#cmdCtrl },
    );
    this.#lockSync = new LockSync(
      (locks) => {
        this.syncsSent.push(locks);
        if (this.syncsSent.length > KEEP_SYNCS) this.syncsSent.shift();
        out.sync(locks);
      },
      () => this.#syncOn && out.controlling(),
      () => this.#syncChanges,
    );
    this.#listen();
    // The shown canvas's device pixels, for the test hook: where the browser has no
    // device-pixel box, its CSS size at the screen's ratio (design/browser-matrix.md).
    const device = new ResizeObserver((entries) => {
      for (const e of entries) {
        const size = devicePixelSize(e, window.devicePixelRatio);
        if (size !== null) this.#device.set(e.target as HTMLCanvasElement, size);
      }
    });
    observeDevicePixels(device, [canvas, gl]);
  }

  /** The display factor: `k` for the page that owns the desktop's size, 1
   * for any other. The canvas and the cursor take it at once. */
  displayFactor(k: number): void {
    const next = k > 0 && Number.isFinite(k) ? k : 1;
    if (next === this.#k) return;
    this.#k = next;
    this.#sizeCanvas();
  }

  /** Zoom: fitted to the box (`true`, the default) or at 100%. */
  zoomFit(fit: boolean): void {
    if (fit === this.#fit) return;
    this.#fit = fit;
    this.#sizeCanvas();
  }

  /** The box the desktop is fitted to, in CSS px: a box of no size (hidden) keeps the last. */
  fitBox(width: number, height: number): void {
    if (!(width > 0 && height > 0)) return;
    if (this.#box !== null && this.#box[0] === width && this.#box[1] === height) return;
    this.#box = [width, height];
    this.#sizeCanvas();
  }

  /** The factor the canvas shows at, for the test hook. */
  get factorShown(): number {
    return this.#shown;
  }

  /** The current epoch's surface, once known. */
  get surfaceSize(): [number, number] | null {
    return this.#surface;
  }

  /** Whether the attachment has presented a frame. */
  get presented(): boolean {
    return this.#presented;
  }

  /** The shown canvas's device-pixel size, once it has presented. */
  canvasDevice(): [number, number] | null {
    if (!this.#presented) return null;
    const size = this.#device.get(this.#canvas);
    return size === undefined ? null : [size[0], size[1]];
  }

  /** Whether the session's lock states are sent: on for a session the page
   * opened (an rdp one's host sets them; a vnc one's adapter, where the server reports its LED
   * state), off for a joined one. A `Sync` is due at the field's next focus, or now if it has
   * the keyboard already; nothing left due from another session carries over. */
  syncLocks(on: boolean, changes = false): void {
    this.#syncOn = on;
    this.#syncChanges = changes;
    this.#lockSync.reset();
    if (on && document.activeElement === this.#input) this.#lockSync.focus();
  }

  /** Cmd as Ctrl, from the setting. */
  cmdCtrl(on: boolean): void {
    this.#cmdCtrl = on;
  }

  /** The key mode, for the test hook. */
  get mode(): KeyMode {
    return this.#keyMode;
  }

  /** Gives the desktop the keyboard: focus goes to its text field, without scrolling to it. */
  focus(): void {
    this.#input.focus({ preventScroll: true });
  }

  /** A toolbar button's keys: after releasing what the user holds, pressed in
   * order and released in reverse, in the session's mode. Focus then returns to the desktop. */
  sendKeys(keys: readonly ToolbarKey[]): void {
    if (this.#live()) {
      this.#release();
      const scan = this.#keyMode === 'scancode';
      const send = ([keysym, scancode]: ToolbarKey, down: boolean) => {
        // A character with no key of its own goes by its keysym, whatever the mode: 0 is no
        // scancode, and the edge ends a connection that sends one.
        if (scancode === 0) this.#key(keysym, down, null);
        else if (scan) this.#scancode(scancode, down, keysym);
        else this.#key(keysym, down, scancode);
      };
      for (const key of keys) send(key, true);
      for (const key of [...keys].reverse()) send(key, false);
    }
    this.focus();
  }

  /** What the session's keys send: scancodes for an rdp target the page opened in physical mode.
   * Held keys of the old mode are released first. */
  keyMode(mode: KeyMode): void {
    if (mode !== this.#keyMode) this.#release();
    this.#keyMode = mode;
  }

  /** Shows the desktop (and the terminal not), or hides it. */
  show(on: boolean): void {
    this.#root.hidden = !on;
    if (!on) {
      this.#release();
      this.#unlock();
    }
  }

  /** Pointer lock, from the session's own full screen: while `on`, a click on the desktop locks
   * the pointer; off, a lock is let go. */
  pointerLock(on: boolean): void {
    this.#lockArmed = on;
    if (!on) this.#unlock();
  }

  /** Whether the pointer is locked to the desktop, for the test hook. */
  get pointerLocked(): boolean {
    return this.#locked;
  }

  #unlock(): void {
    if (this.#locked) document.exitPointerLock();
  }

  /** The pointer's lock began or ended (`pointerlockchange`). The canvas's own root says which
   * element has it: the document names a shadow root's host instead. */
  #lockChanged(): void {
    const element = (this.#canvas2d.getRootNode() as Document | ShadowRoot).pointerLockElement;
    const locked = element !== null && (element === this.#canvas2d || element === this.#gl);
    if (locked === this.#locked) return;
    this.#locked = locked;
    this.#rest = { x: 0, y: 0 };
    this.#pointer.lock(locked);
    this.#drawCursor();
    this.#showCursor();
  }

  /** A new attachment: the epoch counts again from its first, and its egress is known at its
   * first present. */
  begin(): void {
    this.#tally.begin();
    this.#onGl = false;
    this.#presented = false;
    this.#remoteAt = null;
    this.#drawRemote();
  }

  /** Whether the page controls the session: the remote pointer shows only while it doesn't, and
   * the drawn cursor only while it does. */
  controlling(on: boolean): void {
    this.#controlling = on;
    if (!on) this.#unlock();
    this.#drawRemote();
    this.#drawCursor();
    this.#showCursor();
  }

  /** The session's pointer is at (x, y), in desktop pixels (`CursorPosition`). */
  remotePointer(x: number, y: number): void {
    this.#remoteAt = { x, y };
    this.#drawRemote();
  }

  /** What a watched agent just did (`Act`), shown while the page doesn't control the session:
   * Follow along's target glides the agent's pointer there. */
  act(act: Act): void {
    const surface = this.#surface;
    if (this.#controlling || surface === null) return;
    this.#acts.show(act, surface, this.#canvas);
    if (act.kind === 'target' && act.x !== undefined && act.y !== undefined) {
      this.#remote.glide(400);
      this.remotePointer(act.x, act.y);
    }
  }

  /** A watched desktop's agent's marks, as the newest `Marks` has them, or none. */
  marks(marks: Marks | null): void {
    this.#marks.show(marks, this.#canvas);
  }

  /** Draws the remote pointer: hidden while the page controls the session, and before the first
   * position. */
  #drawRemote(): void {
    const at = this.#remoteAt;
    if (at === null || this.#controlling) {
      this.#remote.hide();
      return;
    }
    this.#remote.show(this.#cursor, remotePointerBox(this.#cursor, at.x, at.y), this.#shown, this.#canvas);
  }

  /** Whether the page draws the cursor: the session's controller's, for a shape CSS can't show,
   * and any while the pointer is locked. No shape (0 × 0: the host hid its cursor) is never drawn. */
  get #drawing(): boolean {
    const shape = this.#cursor;
    if (!this.#controlling || shape === null || shape.width === 0 || shape.height === 0) return false;
    return this.#locked || drawnCursor(shape, this.#shown, this.#inverts);
  }

  /** Draws the cursor where the page's pointer is, while the page draws it and the pointer is on
   * the desktop. */
  #drawCursor(): void {
    const at = this.#localAt;
    const shape = this.#cursor;
    if (at === null || shape === null || !this.#drawing) {
      this.#drawn.hide();
      return;
    }
    this.#drawn.show(shape, remotePointerBox(shape, at.x, at.y), this.#shown, this.#canvas);
  }

  /** Where the drawn cursor is, for the test hook: null while it is hidden. */
  drawnCursorAt(): { x: number; y: number } | null {
    return this.#drawn.hidden ? null : this.#localAt;
  }

  /** The canvas that shows: passthrough's layout's, or the 2D one. */
  get #canvas(): HTMLCanvasElement {
    return this.#onGl ? this.#gl : this.#canvas2d;
  }

  /** The attachment's pictures come over `egress`, from its first present, on the WebGL canvas
   * when `gl` (passthrough's layout; a vnc passthrough primary's are on the 2D one): that canvas
   * shows. Over rects and passthrough there is no V stream; off passthrough there are no
   * passthrough stats. */
  egress(egress: Egress, gl: boolean): void {
    this.#tally.setEgress(egress);
    this.#onGl = gl;
    this.#gl.hidden = !gl;
    this.#canvas2d.hidden = gl;
    this.#drawRemote();
    this.#drawCursor();
  }

  /** A passthrough present's stats. */
  passthrough(stats: DesktopStats['passthrough']): void {
    this.#tally.passthrough(stats);
  }

  /** The rects path decoded a JPEG. */
  jpeg(): void {
    this.#tally.jpeg += 1;
  }

  /** A V stream's decoder is configured. */
  video(stream: VideoStream): void {
    this.#tally.video(stream);
  }

  /** An `Epoch` on channel 16. The display worker closes any V stream's decoder there, so the V
   * stream is over even when none of its frames was presented, as when a primary returns to
   * passthrough right after V's key frame. */
  epoch(epoch: number): void {
    this.#tally.setEpoch(epoch);
  }

  /** The new epoch's surface: the canvas's CSS box takes its size at its first present; the
   * session's first surface's at once, when the canvas shows nothing a new size would
   * misplace, so that its first picture waits for no layout. */
  surface(width: number, height: number, gl = false): void {
    const first = this.#surface === null;
    this.#surface = [width, height];
    // A locked pointer's cursor stays on a desktop that became smaller: a press goes where it is.
    const at = this.#localAt;
    if (this.#locked && at !== null && !this.#exists(at)) {
      this.#local({ x: Math.min(at.x, width - 1), y: Math.min(at.y, height - 1) });
    }
    if (!first) return;
    // A layout's pictures come on the WebGL canvas, which is the one shown from its first
    // present (`egress`): shown now, with nothing on either yet, that present waits for no
    // change of the page's. (And the 2D one again, where the WebGL one was shown ahead for a
    // layout that didn't come: `sizeAhead`.)
    if (!this.#presented) this.#showGl(gl);
    this.#sizeCanvas();
  }

  #showGl(gl: boolean): void {
    if (this.#onGl === gl) return;
    this.#onGl = gl;
    this.#gl.hidden = !gl;
    this.#canvas2d.hidden = gl;
  }

  /** The size the desktop about to be opened last had, or (`gl`) the one its passthrough open
   * asks its host for: the canvas's CSS box takes it until the session's first surface is
   * known, so that the page has laid it out by the first picture. With `gl` that canvas is the
   * WebGL one, shown now. */
  sizeAhead(width: number, height: number, gl = false): void {
    if (this.#surface !== null || this.#presented) return;
    this.#showGl(gl);
    this.#ahead = [width, height];
    this.#sizeCanvas();
  }

  /** A frame went onto the canvas, which now shows the surface at its size. `refine` and `key`
   * are a V frame's flags. */
  present(frame: number, at: number, refine: boolean, key: boolean): void {
    this.#tally.present(refine, key);
    this.#pictured();
    this.presents.push({ frame, at, refine });
    if (this.presents.length > KEEP) this.presents.shift();
  }

  /** A still went onto the canvas; it isn't a present. */
  still(source: number, reason: StillReason, width: number, height: number): void {
    this.#tally.still(source, reason, width, height);
    this.#pictured();
  }

  /** A `Screen` went onto the canvas, which now shows the surface at its size; it isn't a
   * present. */
  screen(): void {
    this.#tally.screens += 1;
    this.#pictured();
  }

  /** A still that didn't decode, dropped. */
  stillFailed(): void {
    this.#tally.stillFailed();
  }

  /** The newest present's still reason, if it was a still. */
  lastStill(): StillReason | null {
    return this.#tally.lastStill;
  }

  /** The attachment's egress, once known (`stats().egress` without copying the tally). */
  currentEgress(): Egress | null {
    return this.#tally.egress;
  }

  /** The canvas shows the surface at its size. */
  #pictured(): void {
    this.#presented = true;
    this.#picture = this.#surface;
    this.#sizeCanvas();
  }

  /** The shown canvas's CSS box: the picture (before the first, the surface) at the shown factor, and
   * the cursor and the remote pointer at it when it changes. */
  #sizeCanvas(): void {
    const surface = this.#picture ?? this.#surface ?? this.#ahead;
    this.#laid = surface;
    const k = shownFactor(this.#k, this.#fit ? this.#box : null, surface);
    if (k !== this.#shown) {
      this.#shown = k;
      this.#showCursor();
      this.#remote.repaint();
      this.#drawn.repaint();
      this.#drawRemote();
      this.#drawCursor();
    }
    if (surface === null) return;
    const width = `${surface[0] / k}px`;
    const height = `${surface[1] / k}px`;
    const style = this.#canvas.style;
    if (style.width !== width) style.width = width;
    if (style.height !== height) style.height = height;
    // A desktop smaller than its box stands in the box's middle, and what is drawn over it with it.
    const [left, top] = middle(this.#box, surface[0] / k, surface[1] / k, window.devicePixelRatio).map((v) => `${v}px`);
    if (style.marginLeft !== left) style.marginLeft = left!;
    if (style.marginTop !== top) style.marginTop = top!;
    this.#marks.place(this.#canvas);
    this.#remote.place(this.#canvas);
    this.#drawn.place(this.#canvas);
  }

  stats(): Omit<DesktopStats, 'visibility' | 'lost' | 'presentingTaken'> {
    const c = this.#cursor;
    return {
      ...this.#tally.stats(),
      surface: this.#surface,
      cursor: c === null ? null : { width: c.width, height: c.height, hot_x: c.hot_x, hot_y: c.hot_y },
    };
  }

  /** A surface pixel's centre, in page CSS px (for `page.mouse`). */
  point(x: number, y: number): { x: number; y: number } {
    const rect = this.#canvas.getBoundingClientRect();
    const [w, h] = this.#laid ?? [rect.width || 1, rect.height || 1];
    return { x: rect.left + ((x + 0.5) * rect.width) / w, y: rect.top + ((y + 0.5) * rect.height) / h };
  }

  /** The host's cursor shape, as the canvas's CSS cursor at the display factor. Its PNG is made
   * once, whatever k is: a later k may show a shape this one can't. */
  cursor(shape: CursorState): void {
    this.#cursor = shape;
    this.#inverts = invertsPixels(shape.pixels);
    this.#drawRemote();
    this.#drawCursor();
    const seq = ++this.#cursorSeq;
    if (shape.width === 0 || shape.height === 0) {
      this.#cursorPng(null);
      return;
    }
    const png = new OffscreenCanvas(shape.width, shape.height);
    const context = png.getContext('2d');
    if (context === null) return;
    const pixels = new Uint8ClampedArray(shape.pixels);
    context.putImageData(new ImageData(pixels, shape.width, shape.height), 0, 0);
    // A shape CSS can't show shows its keyword now; one it can, once its PNG is made.
    if (cursorKeyword(shape, this.#shown, this.#inverts, this.#controlling) !== null) this.#showCursor();
    void png.convertToBlob({ type: 'image/png' }).then((blob) => {
      if (seq === this.#cursorSeq) this.#cursorPng(URL.createObjectURL(blob));
    });
  }

  /** The current shape's PNG, or none: the previous one's blob URL is revoked. */
  #cursorPng(url: string | null): void {
    if (this.#cursorUrl !== null) URL.revokeObjectURL(this.#cursorUrl);
    this.#cursorUrl = url;
    this.#showCursor();
  }

  /** Sets the canvases' CSS cursor for the current shape at the current k. */
  #showCursor(): void {
    const shape = this.#cursor;
    if (shape === null) return;
    // A shape whose image shows waits for its PNG; cursorCss gives the keyword of one that doesn't.
    const k = this.#shown;
    if (this.#cursorUrl === null && cursorKeyword(shape, k, this.#inverts, this.#controlling) === null) return;
    const css = cursorCss(this.#cursorUrl ?? '', shape, k, this.#inverts, this.#controlling);
    if (css === this.#cursorShown) return;
    this.#cursorShown = css;
    this.#canvas2d.style.cursor = css;
    this.#gl.style.cursor = css;
  }

  /** The desktop's pixel under an event, by the picture that is shown: until a new size's first
   * picture, the one before, whose pixels are where they were. */
  #at(e: MouseEvent): { x: number; y: number } {
    const [w, h] = this.#laid ?? [1, 1];
    return surfacePoint(e.clientX, e.clientY, this.#canvas.getBoundingClientRect(), w, h);
  }

  /** Whether `p`, on the picture shown, is a place the desktop has: one that became smaller may
   * not, and what was aimed there goes nowhere rather than to its edge. */
  #exists(p: { x: number; y: number }): boolean {
    const [w, h] = this.#surface ?? [1, 1];
    return p.x < w && p.y < h;
  }

  /** Where an event is on the desktop: under pointer lock, the drawn cursor's position. */
  #pointAt(e: MouseEvent): { x: number; y: number } {
    return (this.#locked ? this.#localAt : null) ?? this.#at(e);
  }

  /** A locked pointer's motion: its movement in desktop pixels moves the drawn cursor, kept on the
   * desktop, and goes as relative motion, the fractions carried to the next. */
  #lockedMotion(e: PointerEvent): void {
    const [w, h] = this.#surface ?? [1, 1];
    const [shownW, shownH] = this.#laid ?? [w, h];
    const rect = this.#canvas.getBoundingClientRect();
    const fx = this.#rest.x + (rect.width > 0 ? (e.movementX * shownW) / rect.width : 0);
    const fy = this.#rest.y + (rect.height > 0 ? (e.movementY * shownH) / rect.height : 0);
    const dx = Math.trunc(fx);
    const dy = Math.trunc(fy);
    this.#rest = { x: fx - dx, y: fy - dy };
    const from = this.#localAt ?? { x: w >> 1, y: h >> 1 };
    const clamp = (v: number, max: number) => Math.min(Math.max(v, 0), max - 1);
    const at = { x: clamp(from.x + dx, w), y: clamp(from.y + dy, h) };
    this.#local(at);
    this.#pointer.move(at.x, at.y, dx, dy);
  }

  /** The page's pointer is at `p` on the desktop, or has left it (null): the drawn cursor follows. */
  #local(p: { x: number; y: number } | null): void {
    this.#localAt = p;
    this.#drawCursor();
  }

  #key(keysym: number, down: boolean, code: number | null): void {
    this.#out.keysym(keysym, down, code);
    this.#sent({ keysym, scancode: null, down, at: performance.timeOrigin + performance.now() });
  }

  #scancode(code: number, down: boolean, keysym: number | null): void {
    this.#out.scancode(code, down, keysym);
    this.#sent({ keysym: null, scancode: code, down, at: performance.timeOrigin + performance.now() });
  }

  #sent(key: DesktopKey): void {
    this.keysSent.push(key);
    if (this.keysSent.length > KEEP) this.keysSent.shift();
  }

  /** A desktop is shown and has a surface: its input goes somewhere. */
  #live(): boolean {
    return this.#surface !== null && !this.#root.hidden;
  }

  /** A key event in the session's mode: true if a key was sent for it. */
  #keyEvent(e: KeyLike, down: boolean): boolean {
    if (down && unshifted(e)) {
      // Its character, typed: Shift around its keysym, whatever the mode.
      const keysym = keysymOf(e.key, '')!;
      this.#key(SHIFT_L, true, null);
      this.#key(keysym, true, null);
      this.#key(keysym, false, null);
      this.#key(SHIFT_L, false, null);
      return true;
    }
    const scan = this.#keyMode === 'scancode';
    const tracker = scan ? this.#scancodes : this.#keys;
    const code = down ? tracker.down(e) : tracker.up(e);
    if (code === null) return false;
    if (scan) this.#scancode(code, down, this.#scancodes.meant(code));
    else this.#key(code, down, scancodeOf(e.code));
    return true;
  }

  /** Releases every held key, newest first, and a held button. The key filter forgets what it
   * held and a Control it kept back. */
  #release(): void {
    this.#escapeHeld = false;
    this.#filter.blur();
    for (const [keysym, code] of this.#keys.releaseAllKeys()) this.#key(keysym, false, scancodeOf(code));
    for (const code of this.#scancodes.releaseAll()) this.#scancode(code, false, this.#scancodes.meant(code));
    this.#pointer.releaseButtons();
  }

  #listen(): void {
    for (const c of [this.#canvas2d, this.#gl]) this.#listenOn(c);
    this.#listenKeys();
  }

  /** A canvas's pointer, wheel and focus. */
  #listenOn(c: HTMLCanvasElement): void {
    const live = () => this.#live();
    const motion = 'onpointerrawupdate' in window ? 'pointerrawupdate' : 'pointermove';
    const sync = this.#lockSync;
    c.addEventListener(motion, (e) => {
      if (!live()) return;
      sync.before(e as PointerEvent);
      if (this.#locked) {
        this.#lockedMotion(e as PointerEvent);
        return;
      }
      const p = this.#at(e as PointerEvent);
      if (!this.#exists(p)) return;
      this.#local(p);
      this.#pointer.move(p.x, p.y);
    });
    c.addEventListener('pointerleave', () => {
      if (!this.#locked) this.#local(null);
    });
    const button = (e: PointerEvent) => {
      if (!live()) return;
      sync.before(e);
      this.#filter.beforePointer();
      const p = this.#pointAt(e);
      // A release always goes: its button is held on the desktop.
      if (e.type !== 'pointerup' && !this.#exists(p)) return;
      this.#local(p);
      this.#pointer.buttonsAt(p.x, p.y, swpButtons(e.buttons));
    };
    c.addEventListener('pointerdown', (e) => {
      this.focus();
      // A locked pointer is captured already, and capturing it throws.
      if (!this.#locked) c.setPointerCapture(e.pointerId);
      button(e);
      // In a full screen entered for it, the click locks the pointer too: a user gesture.
      if (this.#lockArmed && !this.#locked && this.#controlling && live()) {
        Promise.resolve(c.requestPointerLock()).catch(() => {});
      }
    });
    // The text field is the desktop's one tab stop: focus that lands on the canvas moves to it.
    c.addEventListener('focus', () => this.focus());
    c.addEventListener('pointerup', button);
    c.addEventListener('contextmenu', (e) => e.preventDefault());
    c.addEventListener(
      'wheel',
      (e) => {
        e.preventDefault();
        if (!live()) return;
        sync.before(e);
        this.#filter.beforePointer();
        const p = this.#pointAt(e);
        if (!this.#exists(p)) return;
        const { dx, dy } = wheelPixels(e.deltaX, e.deltaY, e.deltaMode, c.getBoundingClientRect());
        this.#pointer.wheel(p.x, p.y, dx, dy);
      },
      { passive: false },
    );
  }

  /** Whether a key event is Escape letting the locked pointer go, or its repeat or release: the
   * page's, not the desktop's. */
  #unlockKey(e: KeyboardEvent, down: boolean): boolean {
    if (e.key !== 'Escape') return false;
    if (!down) {
      const held = this.#escapeHeld;
      this.#escapeHeld = false;
      return held;
    }
    if (this.#locked) {
      this.#escapeHeld = true;
      this.#unlock();
      return true;
    }
    // Every keydown until the release is a repeat, whatever `repeat` says: Chrome sends Escape's
    // repeats under the full screen's keyboard lock with `repeat` false. A release that goes
    // elsewhere (the keyboard lost) ends it (`#release()`).
    return this.#escapeHeld;
  }

  /** The text field's keys, text and pastes. */
  #listenKeys(): void {
    const t = this.#input;
    const live = () => this.#live();
    // A key the session's mode has a code for (a scancode or a keysym) is sent, and isn't the
    // browser's. The rules for the rest (composition, the paste and escape chords) are
    // compose.ts's.
    // The lock states go first, then the key filter (AltGr, Cmd as Ctrl) hands the event on.
    t.addEventListener('keydown', (e) => {
      if (!live()) return;
      this.#lockSync.before(e);
      if (this.#unlockKey(e, true)) e.preventDefault();
      else if (this.#filter.keydown(e)) e.preventDefault();
    });
    t.addEventListener('keyup', (e) => {
      if (live()) this.#lockSync.before(e);
      if (this.#unlockKey(e, false)) e.preventDefault();
      else if (this.#filter.keyup(e)) e.preventDefault();
    });
    // The desktop takes the keyboard: its lock states are due. Focus that
    // comes straight back from a canvas (a click) isn't a new one.
    t.addEventListener('focus', (e) => {
      if (e.relatedTarget !== this.#canvas2d && e.relatedTarget !== this.#gl) this.#lockSync.focus();
    });
    // Text that came with no key: an emoji picker's, a dead key's, an IME's once it ends. The
    // field never keeps it: its value is emptied once the text is read.
    t.addEventListener('input', (e) => {
      const input = e as InputEvent;
      if (live()) this.#composer.input(input);
      if (!input.isComposing) t.value = '';
    });
    t.addEventListener('compositionend', (e) => {
      if (live()) this.#composer.compositionend(e.data);
      t.value = '';
    });
    // The local clipboard, read in the paste event the browser fires for its own chord or
    // menu: no permission prompt. Its text, its HTML and its PNG (the rich clipboard), whose
    // bytes come a moment later. The field takes none of it.
    t.addEventListener('paste', (e) => {
      e.preventDefault();
      if (live()) {
        if (e.clipboardData !== null && hasFiles(e.clipboardData) && this.#pasteFiles?.(e.clipboardData) === true) this.#composer.pasteTaken();
        else this.#composer.paste(pastedFormats(e.clipboardData));
      }
      t.value = '';
    });
    // A click on the canvas moves focus there for an instant, and the listener above brings it
    // straight back: that isn't the desktop losing the keyboard, and releases nothing (a release
    // then would let go of the button a drag has just pressed).
    t.addEventListener('blur', (e) => {
      if (e.relatedTarget !== this.#canvas2d && e.relatedTarget !== this.#gl) this.#left();
    });
    // The page's own events, removed by `dispose()`: a closed desktop's view mustn't stay reachable
    // from the page, nor release keys for it, in a page that opens several (the app's workspace).
    const signal = this.#page.signal;
    window.addEventListener('blur', () => this.#left(), { signal });
    // (Where the browser tells of it: a copy here that took no focus, as a screenshot's.)
    navigator.clipboard?.addEventListener?.('clipboardchange', () => this.#out.left?.(), { signal });
    document.addEventListener('pointerlockchange', () => this.#lockChanged(), { signal });
    document.addEventListener(
      'visibilitychange',
      () => {
        if (document.visibilityState === 'hidden') this.#left();
      },
      { signal },
    );
  }

  #left(): void {
    this.#composer.blur();
    this.#out.left?.();
  }

  /** Removes the view's listeners on the window and the document: the session is over. */
  dispose(): void {
    this.#unlock();
    this.#page.abort();
  }
}

/** Whether a `paste` event has files copied on this computer. A copied picture comes as a file too,
 * `image.png`, alone: that is the picture. */
export function hasFiles(data: DataTransfer): boolean {
  const { files } = data;
  return files.length > 0 && !(files.length === 1 && files[0]!.name === 'image.png');
}

/** A `paste` event's formats: its `text/plain`, its `text/html`, and its `image/png`'s bytes,
 * read from the file the browser gives. */
export function pastedFormats(data: DataTransfer | null): Pasted {
  const pasted: Pasted = { text: data?.getData('text/plain') ?? '' };
  const html = data?.getData('text/html') ?? '';
  if (html !== '') pasted.html = html;
  const image = [...(data?.items ?? [])].find((item) => item.kind === 'file' && item.type === 'image/png')?.getAsFile();
  if (image !== null && image !== undefined) {
    pasted.png = image.arrayBuffer().then(
      (buffer) => new Uint8Array(buffer),
      () => null,
    );
  }
  return pasted;
}
