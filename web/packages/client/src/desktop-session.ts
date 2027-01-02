// A desktop session: a vnc or rdp desktop in the container the host gives
// it. The session makes its text field and its two canvases there, a display worker
// (display/worker.ts) that takes the canvases as OffscreenCanvases, a Progressive codec pool, and
// joins the display worker to the net worker with a MessageChannel: the display stream goes from
// one worker to the other, and this thread decodes no pixels.
//
// - **Keyboard and clipboard** (desktop.ts): keys, composed text and pastes arrive at the
//   hidden text field; text copied on the target reaches the local clipboard (clipboard.ts).
// - **Size**: a desktop this session opened follows its box while attached: an rdp one
//   asks for it in device pixels at the screen's scale, a vnc one in CSS pixels, once
//   the session is open (VNC's Open has no size). A vnc server without ExtendedDesktopSize keeps
//   its own size.
// - **Zoom**: `zoom`, `fit` by default, shows a desktop larger than its box
//   scaled down to fit it whole; `100%` shows it at its 100% (one device pixel a desktop pixel for
//   an rdp desktop this session sized, one CSS pixel for any other), scrolling in the box.
// - **Sound**: an rdp target's, played through the session's audio worklet.
// - **The lifecycle**: a hidden page stops presenting, and the gateway hears it.
// - `ready` fires at the display worker's first present after an open or a join.

import { compiledWasm } from './assets.ts';
import { PageAudio, type PostToWorker, playable } from './audio/page.ts';
import { desktopKeys, parseChord } from './chord.ts';
import { type ClipboardFormats, DesktopClipboard, clipboardItemData, formatsOf, isRich, pasteable } from './clipboard.ts';
import { clipDetail, withinLimits } from './compose.ts';
import { DesktopView, PASTE_KEYS, applePlatform } from './desktop.ts';
import { type DesktopRequest, desktopRequest } from './desktop-size.ts';
import { poolSize } from './display/pool.ts';
import { bestWay, type FileMoves } from './file-transfers.ts';
import { PasteFiles } from './paste-files.ts';
import { sessionWorker } from './workers.ts';
import type { Cover, FromDisplay, Look, LookAsk, ToDisplay } from './display/protocol.ts';
import { type DecoderHost, chooseEgress, decodableCodecs, desktopMode, joinEgress, openEgress } from './egress.ts';
import { isLayoutSetting, type KeyboardChoice, type LayoutSetting, keyboardMode } from './keyboard.ts';
import { browserLayout } from './layouts.ts';
import { Lifecycle, type LifecycleAction } from './lifecycle.ts';
import type { FromWorker, NetState, PointerSent, SessionState } from './net/protocol.ts';
import { sessionBusy } from './net/protocol.ts';
import { realClock } from './pointer.ts';
import { ResizeRequester } from './resize.ts';
import { type DesktopSize, SalsaSession, type SessionEventMap, type SessionOptions } from './session.ts';
import { lastSurface, rememberSurface } from './surface-memory.ts';
import { EGRESSES, type Egress, type KeyboardLayoutId, type VideoCodec } from './swp/index.ts';
import { scriptUrl } from './trusted-types.ts';

/** The last `Pointer`s the net worker sent, for the test hook. */
const POINTERS_KEPT = 1000;
/** The last `Resize`s kept for the test hook. */
const RESIZES_KEPT = 100;

/** `zoom`'s values. */
export type DesktopZoom = 'fit' | '100%';

/** `fullscreen()`'s options. */
export interface DesktopFullscreenOptions {
  /** A click on the desktop locks the pointer to it while the full screen lasts (design §9). */
  pointerLock?: boolean;
}

/** The egress a desktop asks for: `auto` (the default) lets the library
 * choose (V, rects where the browser decodes none of the gateway's video codecs, passthrough for an rdp open in desktop
 * mode); `v`, `rects` (lossless) and `passthrough` are asked for as given, and `stills` asks a join
 * for stills (an open sends V). */
export type DesktopEgress = 'auto' | 'v' | 'rects' | 'passthrough' | 'stills';

/** A desktop session's options: a session's, and the egress it asks for. */
export interface DesktopSessionOptions extends SessionOptions {
  /** Default `auto`; another value reads as `auto`. */
  readonly egress?: DesktopEgress;
}

/** `keyboardLayout`'s values: `auto`, `translated`, or a layout. */
export type KeyboardLayoutSetting = 'auto' | 'translated' | KeyboardLayoutId;

/** What a desktop shows of itself: the `details` event and property. */
export interface DesktopDetails {
  /** How its picture comes; null before the first picture. */
  readonly egress: 'v' | 'rects' | 'passthrough' | 'stills' | null;
  /** Why V's newest picture is a still. */
  readonly still: 'budget' | 'behind' | null;
  /** The surface's size from the attachment's first present; `scale` is what this session asked for,
   * 100 when it asked for none (a vnc desktop, or a join). */
  readonly display: { readonly width: number; readonly height: number; readonly scale: number } | null;
  /** An rdp desktop this session opened: its keyboard's mode and layout; null otherwise. */
  readonly keyboard: { readonly mode: 'physical' | 'translated'; readonly layout: KeyboardLayoutId | null } | null;
  readonly sound: 'none' | 'suspended' | 'muted' | 'playing';
}

/** The events a desktop session dispatches: a session's, and `details`. */
export interface DesktopEventMap extends SessionEventMap<DesktopSize> {
  /** A member of `details` changed (not at every present). */
  details: CustomEvent<DesktopDetails>;
}

/** Whether files pasted on the desktop go to its clipboard. */
function takesPaste(moves: FileMoves): boolean {
  return moves.offered !== null && bestWay(moves.offered, 'upload') === 'clipboard';
}

const NO_DETAILS: DesktopDetails = { egress: null, still: null, display: null, keyboard: null, sound: 'none' };

/** The keyboard's settings: the layout (`auto`, `translated` or one), and Cmd as Ctrl. */
export interface KeyboardSettings {
  layout: LayoutSetting;
  cmdCtrl: boolean;
}

/** What the desktop player (player/recording-player.ts) takes of the display worker. */
export interface DesktopPlayerLink {
  /** Whether it took `m`. */
  take(m: FromDisplay): boolean;
  /** The page was hidden. */
  hidden(): void;
  stats(): { frames: number };
}

/** @internal What a demonstration's tap is told: a pointer's position and buttons (SWP's), or a
 * keysym pressed or released. */
export type TappedInput =
  | { readonly kind: 'pointer'; readonly x: number; readonly y: number; readonly buttons: number }
  | { readonly kind: 'key'; readonly keysym: number; readonly down: boolean };

/** What desktop mode needs, as the display worker and the codec probe report it. */
export interface DesktopModeState {
  wasm: boolean;
  webgl2: boolean;
  h264: boolean;
  pool: number;
  renderer: string | null;
}

export class DesktopSession extends SalsaSession<DesktopSize> {
  readonly #view: DesktopView;
  readonly #canvas: HTMLCanvasElement;
  readonly #gl: HTMLCanvasElement;
  readonly #input: HTMLTextAreaElement;
  readonly #display: Worker | null = null;
  /** The vnc target `open()` named, whose desktop's size is remembered for its next open; null
   * for an rdp target's and a joined session's. */
  #sized: string | null = null;
  readonly #codecs: Worker[] = [];
  readonly #audio: PageAudio;
  #audioPost: PostToWorker;
  readonly #lifecycle: Lifecycle;
  readonly #clipboard: DesktopClipboard;
  readonly #pasted = new PasteFiles();
  #moves: FileMoves | null = null;
  readonly #resizer: ResizeRequester;
  readonly #mode: DesktopModeState = { wasm: false, webgl2: false, h264: false, pool: 0, renderer: null };
  readonly #modeKnown: Promise<unknown>;
  #glKnown: () => void = () => {};
  #codecsKnown: () => void = () => {};
  /** The codecs of the gateway's video that the browser decodes with WebCodecs. */
  readonly #video: Promise<VideoCodec[]>;
  readonly #egress: Promise<Egress>;
  /** The egress the host asked for (the page's `?egress=`, or the `egress` option); null for the
   * library's choice. */
  readonly #asked: Egress | null;
  readonly #keyboard: { settings: KeyboardSettings; detected: Promise<KeyboardLayoutId | null> };
  #detected: KeyboardLayoutId | null = null;
  #keyboardChoice: KeyboardChoice | null = null;
  #details: DesktopDetails = NO_DETAILS;
  /** An own link's sound: whether the page can play it, and whether `audioAsk` went. */
  readonly #playable: Promise<'opus' | 'aac' | null> | null = null;
  #audioAsked = false;
  /** `Lost` messages sent, for the test hook. */
  #lostSent = 0;
  /** The display worker's newest `presenting` taken, and the presents counted when it said so. */
  #presentingTaken: { on: boolean; frames: number } | null = null;
  #asks = 0;
  /** What waits for the display worker's `answer`, by its ask's id. */
  readonly #displayReplies = new Map<number, (answer: never) => void>();
  #player: DesktopPlayerLink | null = null;
  /** The size an rdp open last asked for (`Open.size`); null before one. */
  #requestedDesktop: [number, number] | null = null;
  /** The `Open`'s request: an rdp open's, null for any other. */
  #openRequest: DesktopRequest | null = null;
  /** Whether this session opened its desktop as a vnc one: it measures its box in CSS pixels. */
  #cssSized = false;
  /** Whether this session opened its desktop: while attached it owns its size. */
  #ownsOpen = false;
  #zoom: DesktopZoom = 'fit';
  #followAlong = false;
  readonly #resizesSent: { width: number; height: number; scale: number; at: number }[] = [];
  readonly #pointersSent: PointerSent[] = [];
  /** The transport of the connection, for the test hook. */
  #transport: string | null = null;
  #size: DesktopSize | null = null;

  constructor(container: HTMLElement, options: DesktopSessionOptions) {
    super(container, options);
    this.#asked = EGRESSES.find((e) => e === options.egress) ?? null;
    this.#keyboard = {
      settings: { layout: 'auto', cmdCtrl: applePlatform() },
      detected: browserLayout(),
    };
    void this.#keyboard.detected.then((id) => {
      this.#detected = id;
    });
    // The text field and the canvases.
    const input = document.createElement('textarea');
    input.className = 'desktop-input';
    input.dataset['testid'] = 'desktop-input';
    input.setAttribute('aria-label', 'Desktop keyboard input');
    input.setAttribute('autocapitalize', 'off');
    input.setAttribute('autocomplete', 'off');
    input.setAttribute('autocorrect', 'off');
    input.spellcheck = false;
    // The screen is an application, named, to a screen reader (design/validation.md §7): its keys
    // are the desktop's, which the reader leaves alone there.
    const screen = (c: HTMLCanvasElement) => {
      c.tabIndex = -1;
      c.setAttribute('part', 'screen');
      c.setAttribute('role', 'application');
      c.setAttribute('aria-label', 'Remote desktop');
    };
    const canvas = document.createElement('canvas');
    canvas.dataset['testid'] = 'desktop-canvas';
    screen(canvas);
    const gl = document.createElement('canvas');
    gl.dataset['testid'] = 'desktop-gl';
    screen(gl);
    gl.hidden = true;
    container.append(input, canvas, gl);
    this.#input = input;
    this.#canvas = canvas;
    this.#gl = gl;

    this.#audioPost = (m, t) => this.link?.post(m, t);
    let workletUrl: string | URL = this.assets.audioWorklet;
    try {
      workletUrl = scriptUrl(this.assets.audioWorklet, this.assets.base);
    } catch {
      // The sound fails alone; the worker's failure says why.
    }
    this.#audio = new PageAudio((m, t) => this.#audioPost(m, t), workletUrl);
    this.#audio.onchange = () => this.#detailsChanged();
    // A session that connects asks for sound: the answer is known before a
    // click, so that the click's `ensure()` may start the context.
    if (!this.offline) {
      this.#playable = playable();
      void this.#playable.then((codec) => {
        if (!this.#audioAsked) this.#audio.asked = codec !== null;
      });
    }
    // A click into a desktop resumes a context the browser holds suspended.
    this.on(container, 'pointerdown', () => this.#audio.ensure(), { capture: true });

    this.#lifecycle = new Lifecycle((action: LifecycleAction) => this.#lifecycleAction(action), {
      setTimeout: (f, ms) => setTimeout(f, ms),
      clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    });
    const visibility = () => this.#lifecycle.documentHidden(document.visibilityState === 'hidden');
    document.addEventListener('visibilitychange', visibility);
    this.onDispose(() => document.removeEventListener('visibilitychange', visibility));
    visibility();

    // A desktop's text on its way to the local clipboard: through a copy
    // chord's promise, or directly. A write the browser refuses is told in the `clipboard` event.
    this.#clipboard = new DesktopClipboard(
      {
        writeText: (text) =>
          navigator.clipboard.writeText(text).then(
            () => this.emit('clipboard', { text, written: true, formats: ['text'] }),
            (e: unknown) => {
              this.emit('clipboard', { text, written: false, formats: ['text'] });
              throw e;
            },
          ),
        writePromised: (text) => {
          // A browser without the API, or without `ClipboardItem`, refuses like any other.
          const blob = text.then((t) => new Blob([t], { type: 'text/plain' }));
          blob.catch(() => {});
          let written: Promise<void>;
          try {
            written = navigator.clipboard.write([new ClipboardItem({ 'text/plain': blob })]);
          } catch (e) {
            written = Promise.reject(e);
          }
          return written.then(
            async () => this.emit('clipboard', { text: await text, written: true, formats: ['text'] }),
            async (e: unknown) => {
              const t = await text.catch(() => null);
              if (t !== null) this.emit('clipboard', { text: t, written: false, formats: ['text'] });
              throw e;
            },
          );
        },
        // A rich copy: one item with every format it brought.
        write: (clip) => {
          const detail = (written: boolean) => ({ text: clip.text ?? '', written, formats: formatsOf(clip) });
          let written: Promise<void>;
          try {
            written = navigator.clipboard.write([new ClipboardItem(clipboardItemData(clip))]);
          } catch (e) {
            written = Promise.reject(e);
          }
          return written.then(
            () => this.emit('clipboard', detail(true)),
            (e: unknown) => {
              this.emit('clipboard', detail(false));
              throw e;
            },
          );
        },
      },
      realClock,
    );

    this.#view = new DesktopView(container, canvas, gl, input, {
      pointer: (pointer) => {
        this.link?.post({ type: 'pointer', pointer });
        this.tap?.({ kind: 'pointer', x: pointer.x, y: pointer.y, buttons: pointer.buttons });
      },
      keysym: (keysym, down, code) => {
        this.link?.post({ type: 'keysym', keysym, down, code });
        this.tap?.({ kind: 'key', keysym, down });
      },
      // Physical mode: the tap is told the keysym the key means, as a translated key's.
      scancode: (code, down, keysym) => {
        this.link?.post({ type: 'scancode', code, down });
        if (keysym !== null) this.tap?.({ kind: 'key', keysym, down });
      },
      clipboard: (clip) => {
        if (this.#pasted.sends(clip)) this.#sendClipboard(clip);
      },
      pasteFiles: (data) => {
        const moves = this.#moves;
        if (moves === null || !takesPaste(moves) || !this.controlling()) return false;
        this.#pasteFiles(moves, data);
        return true;
      },
      // A format the wire can't carry is left out here, and named.
      clipboardTooLarge: (format) => this.#ownNotice('clipboard_to_remote', 'blocked', clipDetail('size', format)),
      copyChord: () => this.#clipboard.copyChord(),
      left: () => this.#pasted.left(),
      // The `escape` event first: unless it is prevented, the keyboard
      // leaves the desktop, and an own full screen ends.
      escape: () => this.escaped(),
      controlling: () => this.controlling(),
      sync: (locks) => this.link?.post({ type: 'sync', locks }),
      chord: () => this.chord,
    });
    this.#view.cmdCtrl(this.#keyboard.settings.cmdCtrl);

    // Leaving a page that controls a desktop asks first: Ctrl+W, Ctrl+T and
    // Ctrl+N belong to the browser and can't be sent, so a slip of the hand shouldn't cost it.
    const unload = (e: BeforeUnloadEvent) => {
      if (this.controlled()) e.preventDefault();
    };
    window.addEventListener('beforeunload', unload);
    this.onDispose(() => window.removeEventListener('beforeunload', unload));

    // When the session asks the host for another desktop.
    this.#resizer = new ResizeRequester((asked) => {
      this.link?.post({ type: 'desktopResize', ...asked });
      this.#resizesSent.push({ ...asked, at: performance.timeOrigin + performance.now() });
      if (this.#resizesSent.length > RESIZES_KEPT) this.#resizesSent.shift();
      this.#detailsChanged();
    });
    const follow = new ResizeObserver(() => this.follow());
    follow.observe(container);
    this.onDispose(() => follow.disconnect());
    // A move to a screen of another ratio changes the desktop's request.
    this.watchRatio(() => this.follow());

    this.#modeKnown = Promise.all([
      new Promise<void>((resolve) => (this.#glKnown = resolve)),
      new Promise<void>((resolve) => (this.#codecsKnown = resolve)),
    ]);
    // The desktop egress, chosen once, before the first Open, Join or Resume: V unless
    // the host asks for rects, or the browser decodes none of the gateway's video codecs with
    // WebCodecs. Which it decodes goes with each Open, Join and Resume (`videoAsk`).
    this.#video = decodableCodecs(window as unknown as DecoderHost);
    this.#egress = chooseEgress(this.#asked, async () => (await this.#video).length > 0);
    // The one place `#mode.h264` is set: who reads it waits for `#video` first, and so for this.
    void this.#video.then((codecs) => {
      this.#mode.h264 = codecs.includes('h264');
    });

    // The display worker, with the canvases and its port to the net worker; the Progressive pool,
    // each with a port to the display worker, which posts them the codecs.
    let display: Worker | null = null;
    try {
      // Each one `prepareSessions()` started ahead, if one is ready (workers.ts).
      display = sessionWorker(scriptUrl(this.assets.displayWorker, this.assets.base), 'salsa-display');
      const pool: MessagePort[] = [];
      for (let k = 0; k < poolSize(navigator.hardwareConcurrency); k++) {
        const codec = sessionWorker(scriptUrl(this.assets.codecWorker, this.assets.base), `salsa-codec-${k}`);
        this.#codecs.push(codec);
        // A load failure is a plain `error` event (an exception in a running worker is an
        // `ErrorEvent`): the files at the assets base lack this worker.
        codec.addEventListener('error', (e) => {
          if (!(e instanceof ErrorEvent)) this.assetsFailed();
        });
        const channel = new MessageChannel();
        codec.postMessage({ type: 'port', port: channel.port1 }, [channel.port1]);
        pool.push(channel.port2);
      }
      const channel = new MessageChannel();
      const offscreen = canvas.transferControlToOffscreen();
      const glOffscreen = gl.transferControlToOffscreen();
      // `salsa.compose` in the page's storage names the passthrough compositor (software-gl.ts).
      let compose: string | null = null;
      try {
        compose = localStorage.getItem('salsa.compose');
      } catch {
        // No storage here: the browser's WebGL decides.
      }
      const init: ToDisplay = { type: 'init', canvas: offscreen, gl: glOffscreen, port: channel.port2, pool, compose };
      display.postMessage(init, [offscreen, glOffscreen, channel.port2, ...pool]);
      this.link?.post({ type: 'displayPort', port: channel.port1 }, [channel.port1]);
    } catch (e) {
      console.warn('salsa: the display worker could not be made', e);
    }
    this.#display = display;
    let heard = false;
    display?.addEventListener('message', (e: MessageEvent<FromDisplay>) => {
      heard = true;
      this.#fromDisplay(e.data);
    });
    // A display worker that fails before it posts anything didn't load: nothing could be drawn.
    display?.addEventListener('error', () => {
      if (!heard) this.assetsFailed();
    });
    // The browser's RDP codecs: compiled once, from the assets' origin, and
    // posted to the display worker as a `WebAssembly.Module`; the display worker fetches nothing.
    // A browser without WebAssembly SIMD fails to compile it, and isn't in desktop mode.
    void compiledWasm(this.assets.codecsWasm)
      .catch(() => null)
      .then((module) => {
        const codecs: ToDisplay = { type: 'codecs', module };
        this.#display?.postMessage(codecs);
      });
  }

  // --- The public surface.

  /** The desktop's size in desktop pixels, once it has presented. */
  get size(): DesktopSize | null {
    return this.#size;
  }

  /** Opens `target`. `protocol` says what it is: `vnc` (the default) asks for the container's size
   * in CSS pixels once open and follows it, where the server can resize; `rdp` asks for the
   * container's size in device pixels and follows it, with the keyboard's layout and the sound. */
  open(target: string, protocol: 'vnc' | 'rdp' = 'vnc'): void {
    if (typeof target !== 'string' || target === '') throw new TypeError('open() needs a target name');
    if (protocol !== 'vnc' && protocol !== 'rdp') throw new TypeError(`open(): protocol is vnc or rdp, not ${String(protocol)}`);
    // The ticket is asked now: the `Open` waits for what this browser draws and decodes.
    const attach = this.beginAttach(target);
    if (this.broken) return;
    // In the caller's own task (a click's), so that the context may start. A vnc desktop has
    // no sound, and makes none: the context took the click's task 8 ms to make, ahead of
    // everything that waited for that task to end, the ticket's answer first.
    this.#audio.soundless = protocol === 'vnc';
    this.#audio.ensure();
    this.#view.show(true);
    // A vnc desktop's size is its server's: the canvas takes the one it had last time now, so
    // that the page has laid it out by the first picture (surface-memory.ts). An rdp desktop's
    // is the one this page asks for, and its pictures come on a canvas of their own.
    this.#sized = protocol === 'vnc' ? target : null;
    const last = this.#sized === null ? null : lastSurface(target);
    if (last !== null) {
      const size: ToDisplay = { type: 'size', width: last[0], height: last[1] };
      this.#display?.postMessage(size);
      this.#view.sizeAhead(last[0], last[1]);
    }
    // A container that measures 0 × 0 (hidden) asks for no size.
    const request = protocol === 'rdp' && !this.unmeasurable() ? this.measure() : null;
    this.openDesktop(target, protocol, request, attach).catch((e: unknown) =>
      this.attachFailed(attach, e),
    );
  }

  /** Joins the session `session` as a viewer. */
  join(session: string): void {
    if (typeof session !== 'string' || session === '') throw new TypeError('join() needs a session id');
    const attach = this.beginAttach();
    if (this.broken) return;
    this.#sized = null;
    this.#view.show(true);
    this.joining();
    // A full primary's egress where the page can draw it: a watcher who takes over an agent's
    // rdp desktop comes to passthrough.
    Promise.all([this.#egress, this.#inDesktopMode()]).then(
      ([fallback, desktop]) => {
        const egress = joinEgress(this.#asked, desktop, fallback);
        void Promise.all([this.#askAudio(), this.#askVideo()]).then(() => {
          if (this.current(attach)) this.link?.post({ type: 'join', sessionId: session, egress });
        });
      },
      (e: unknown) => this.attachFailed(attach, e),
    );
  }

  /** Gives the keyboard to the desktop's text field. */
  focus(): void {
    this.#view.focus();
  }

  /** Presses the chord's modifiers and key, then releases them in reverse, in the session's key
   * mode, while the session is open and this is its controller. */
  sendKeys(chord: string): void {
    const keys = desktopKeys(parseChord(chord));
    // The view sends only while this session controls the desktop, then gives it the keyboard.
    this.#view.sendKeys(keys);
  }

  /** Moves the session's files with `moves` (`SalsaSession.useFiles`). Where the desktop's clipboard
   * takes files, a paste of files copied on this computer puts them there first; and while files
   * of the page's are there, a paste leaves them there until this computer's clipboard has
   * something new. */
  override useFiles(moves: FileMoves): void {
    super.useFiles(moves);
    this.#moves = moves;
    moves.addEventListener('change', () => this.#pasted.moved(moves.list));
    // A copy of files there takes the clipboard, and a paste there leaves it to them.
    let copied = '';
    moves.addEventListener('copied', () => {
      const offer = moves.copied.findLast((c) => c.way === 'clipboard')?.offer ?? '';
      if (offer !== '' && offer !== copied) this.#pasted.copiedThere();
      copied = offer;
    });
  }

  /** Files copied on this computer, pasted: once the desktop's clipboard has them, the paste's keys. */
  #pasteFiles(moves: FileMoves, data: DataTransfer): void {
    void moves.drop(data).then(
      (move) => {
        // (Another way than the clipboard has nothing to paste there.)
        if (move?.way !== 'clipboard') return;
        const sent = () => {
          const now = moves.list.find((m) => m.id === move.id);
          if (now?.state === 'queued' || now?.state === 'retrying') return;
          moves.removeEventListener('change', sent);
          if (now?.state === 'waiting' || now?.state === 'going') this.sendKeys('Ctrl+V');
        };
        moves.addEventListener('change', sent);
        sent();
      },
      () => {},
    );
  }

  /** Sends `text` as the desktop's clipboard, then its paste keys (Shift+Insert). */
  paste(text: string): void {
    this.pasteFormats({ text: String(text) });
  }

  /** Sends a clipboard's formats as the desktop's clipboard, then its paste keys (Shift+Insert):
   * its text, and its HTML and PNG (the rich clipboard), which an RDP desktop takes too. A
   * format that is empty, or an image that isn't a PNG, is left out; so is one over the wire's
   * limit, with a notice that names it, and the rest goes. */
  pasteFormats(formats: ClipboardFormats): void {
    const { clip, tooLarge } = withinLimits(pasteable(formats));
    if (tooLarge !== null) this.#ownNotice('clipboard_to_remote', 'blocked', clipDetail('size', tooLarge));
    if (clip.text === undefined && !isRich(clip)) return;
    if (!this.controlled()) return;
    this.#pasted.sent();
    this.#sendClipboard(clip);
    this.#view.sendKeys(PASTE_KEYS);
  }

  /** Puts `element` (default: the container) in full screen, with the keyboard locked where the
   * browser allows it. Rejects when the browser refuses. With `pointerLock`, a click on the
   * desktop then locks the pointer to it, until Escape or the full screen's end (design §9): for
   * a program that takes the mouse, such as a game or a 3D view, which an rdp host that takes
   * relative input gets as relative motion. */
  async fullscreen(element: Element = this.container, options: DesktopFullscreenOptions = {}): Promise<void> {
    if (!(element instanceof HTMLElement)) throw new TypeError('fullscreen() needs an element');
    await this.enterFullscreen(element, () => this.state?.status === 'open');
    if (options.pointerLock !== true || document.fullscreenElement !== element) return;
    this.#view.pointerLock(true);
    const ended = () => {
      if (document.fullscreenElement === element) return;
      this.#view.pointerLock(false);
      document.removeEventListener('fullscreenchange', ended);
    };
    document.addEventListener('fullscreenchange', ended);
  }

  override addEventListener<K extends keyof DesktopEventMap>(
    type: K,
    listener: (this: DesktopSession, ev: DesktopEventMap[K]) => unknown,
    options?: boolean | AddEventListenerOptions,
  ): void;
  override addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
  override addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void {
    super.addEventListener(type, listener, options);
  }

  override removeEventListener<K extends keyof DesktopEventMap>(
    type: K,
    listener: (this: DesktopSession, ev: DesktopEventMap[K]) => unknown,
    options?: boolean | EventListenerOptions,
  ): void;
  override removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
  override removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void {
    super.removeEventListener(type, listener, options);
  }

  // --- What Salsa's own code and its test hook read.

  /** @internal The desktop's view: its keys, pointer, presents and stats. */
  get view(): DesktopView {
    return this.#view;
  }

  /** @internal The desktop's canvases (the desktop player moves them into its box). */
  get canvases(): { canvas: HTMLCanvasElement; gl: HTMLCanvasElement; input: HTMLTextAreaElement } {
    return { canvas: this.#canvas, gl: this.#gl, input: this.#input };
  }

  /** @internal The session's sound. */
  get audio(): PageAudio {
    return this.#audio;
  }

  /** @internal Where the sound's worklet port goes (the desktop player takes it). */
  set audioPost(post: PostToWorker) {
    this.#audioPost = post;
  }

  /** @internal The text on its way to the local clipboard. */
  get clipboard(): DesktopClipboard {
    return this.#clipboard;
  }

  /** @internal */
  get lifecycle(): Lifecycle {
    return this.#lifecycle;
  }

  /** @internal */
  get lostSent(): number {
    return this.#lostSent;
  }

  /** @internal */
  get presentingTaken(): { on: boolean; frames: number } | null {
    return this.#presentingTaken;
  }

  /** @internal What desktop mode needs, as known so far. */
  get mode(): DesktopModeState {
    return this.#mode;
  }

  /** @internal The resize requester. */
  get resizer(): ResizeRequester {
    return this.#resizer;
  }

  /** @internal The size an rdp open last asked for. */
  get requestedDesktop(): [number, number] | null {
    return this.#requestedDesktop;
  }

  /** @internal The `Open`'s request. */
  get openRequest(): DesktopRequest | null {
    return this.#openRequest;
  }

  /** @internal Whether this session owns the desktop's size (it opened it). */
  get ownsOpen(): boolean {
    return this.#ownsOpen;
  }

  /** @internal Whether this session measures its box in CSS pixels: it opened a vnc desktop. */
  get cssSized(): boolean {
    return this.#cssSized;
  }

  /** @internal The `Resize`s sent since the last Open or Join. */
  get resizesSent(): readonly { width: number; height: number; scale: number; at: number }[] {
    return this.#resizesSent;
  }

  /** @internal The `Pointer`s the net worker sent. */
  get pointersSent(): readonly PointerSent[] {
    return this.#pointersSent;
  }

  /** @internal The connection's transport (the sound's hook reads it). */
  get transport(): string | null {
    return this.#transport;
  }

  /** @internal The open rdp session's keyboard: its mode and layout; null for any other. */
  get keyboardChoice(): KeyboardChoice | null {
    return this.#keyboardChoice;
  }

  /** @internal The layout the browser reported, once known. */
  get detectedLayout(): KeyboardLayoutId | null {
    return this.#detected;
  }

  /** @internal The egress chosen for this page. */
  get egress(): Promise<Egress> {
    return this.#egress;
  }

  /** @internal What the desktop player's capabilities are. */
  async capabilities(): Promise<{ webgl2: boolean; wasm: boolean; h264: boolean }> {
    await this.#modeKnown;
    await this.#video;
    return { webgl2: this.#mode.webgl2, wasm: this.#mode.wasm, h264: this.#mode.h264 };
  }

  /** @internal The desktop player takes the display worker's messages first. */
  set player(p: DesktopPlayerLink | null) {
    this.#player = p;
  }

  /** @internal A message to the display worker. */
  toDisplay(message: ToDisplay, transfer: Transferable[] = []): void {
    this.#display?.postMessage(message, transfer);
  }

  /** @internal A look at what the canvas shows, for the app's page (display/look.ts). */
  look(ask: LookAsk): Promise<Look | null> {
    return this.askDisplay((id) => ({ type: 'look', id, ask, asked: Date.now() }));
  }

  /** @internal Where the looks of a demonstration so far, in order, show what was typed in
   * `fields`; null lets them go. */
  covers(fields: readonly number[] | null): Promise<readonly Cover[][]> {
    return this.askDisplay((id) => ({ type: 'covers', id, fields }));
  }

  /** @internal A demonstration's tap: while set, it is told each
   * pointer state and keysym the page sends the desktop, as it is sent (a scancode as the keysym
   * its key means). */
  tap: ((input: TappedInput) => void) | null = null;

  /** @internal Whether this session controls an open desktop: what full screen and a paste need. */
  controlled(): boolean {
    return this.controlling() && this.state?.desktop === true;
  }

  /** @internal What the desktop's box asks for now: its whole bounding box,
   * in device pixels at the screen's ratio; in CSS pixels at 100% for a vnc desktop this session
   * opened (an X desktop doesn't apply a scale, so its text keeps its size). */
  measure(): DesktopRequest {
    const box = this.container.getBoundingClientRect();
    return desktopRequest(box.width, box.height, this.#cssSized ? 1 : window.devicePixelRatio);
  }

  /** @internal Opens `target` as `protocol`: `request` is an rdp open's measured box. Resolves
   * once `openDesktop` is posted, or not posted because attachment `attach` (the session's own
   * open) was closed meanwhile. */
  async openDesktop(target: string, protocol: 'vnc' | 'rdp', request: DesktopRequest | null, attach?: number): Promise<void> {
    // An open owns the desktop's size even when it asked for none: a vnc one always (its Open has
    // no size), an rdp one when its container measured 0 × 0 (hidden). It asks once the session
    // is open and the container has a size.
    this.#audio.soundless = protocol === 'vnc';
    this.opening(request, protocol === 'vnc');
    this.keyboardFor(protocol === 'rdp' ? await this.chooseKeyboard() : null, protocol === 'vnc');
    await this.postOpen(target, protocol, attach);
  }

  /** @internal An open begins: the size to ask for (an rdp open's, or none), which this session
   * then owns while attached, measured in CSS pixels when `css` (a vnc desktop's). */
  opening(request: DesktopRequest | null, css: boolean): void {
    this.#requestedDesktop = request === null ? null : [request.width, request.height];
    this.#openRequest = request;
    this.#resizesSent.length = 0;
    this.#ownsOpen = true;
    this.#cssSized = css;
    this.#resizer.opened(request);
  }

  /** @internal An rdp desktop's keyboard: its mode and layout, decided at
   * the open and kept for the session. */
  async chooseKeyboard(): Promise<KeyboardChoice> {
    const k = this.#keyboard;
    return keyboardMode(k.settings.layout, await k.detected);
  }

  /** @internal The open's keyboard: an rdp desktop's choice, or null (a vnc desktop's keys are
   * keysyms, with no layout). The lock states go to an rdp desktop the page opened, and to a vnc
   * one (`vnc`), whose adapter sets the server's to them where the server reports its own. */
  keyboardFor(choice: KeyboardChoice | null, vnc = false): void {
    this.#keyboardChoice = choice;
    this.#view.syncLocks(choice !== null || vnc, vnc);
    this.#detailsChanged();
  }

  /**
   * The keyboard layout an rdp desktop opens with: `auto` (detect the browser's),
   * `translated`, or one of the layouts. Default `auto`. Read at each rdp open; another value is a
   * `RangeError`.
   */
  get keyboardLayout(): KeyboardLayoutSetting {
    return this.#keyboard.settings.layout;
  }

  set keyboardLayout(layout: KeyboardLayoutSetting) {
    if (!isLayoutSetting(String(layout))) {
      throw new RangeError(`keyboardLayout is auto, translated or a layout id, not ${JSON.stringify(layout)}`);
    }
    this.#keyboard.settings.layout = layout;
  }

  /** Whether Cmd acts as Ctrl. Default: on for an Apple platform. Live. */
  get cmdCtrl(): boolean {
    return this.#keyboard.settings.cmdCtrl;
  }

  set cmdCtrl(on: boolean) {
    this.#keyboard.settings.cmdCtrl = Boolean(on);
    this.#view.cmdCtrl(Boolean(on));
  }

  /** Whether the desktop's sound is muted. Default false. Live. */
  get muted(): boolean {
    return this.#audio.muted;
  }

  set muted(muted: boolean) {
    this.#audio.muted = Boolean(muted);
  }

  /**
   * The desktop's zoom: `fit` (the default) shows a desktop larger than its box
   * scaled down to fit it whole, never scaled up; `100%` shows it one CSS pixel a desktop pixel
   * (one device pixel, for an rdp desktop this session sized), scrolling in the box. The pointer
   * lands on the desktop pixel under it at either. Live; another value is a `RangeError`.
   */
  get zoom(): DesktopZoom {
    return this.#zoom;
  }

  set zoom(zoom: DesktopZoom) {
    if (zoom !== 'fit' && zoom !== '100%') throw new RangeError(`zoom is fit or 100%, not ${JSON.stringify(zoom)}`);
    this.#zoom = zoom;
    this.#view.zoomFit(zoom === 'fit');
  }

  /**
   * Follow along: while it is on and this page watches an agent's desktop,
   * each of the agent's pointer actions that presses or scrolls shows its target first, and goes
   * 600 ms later, for every watcher. Default false. Live: it ends when this page leaves.
   */
  get followAlong(): boolean {
    return this.#followAlong;
  }

  set followAlong(on: boolean) {
    this.#followAlong = Boolean(on);
    this.link?.post({ type: 'followAlong', on: this.#followAlong });
  }

  /** What the desktop shows of itself: its egress, display, keyboard and sound. */
  get details(): DesktopDetails {
    return this.#details;
  }

  /** An open's or a join's `videoAsk`: the codecs of the gateway's video the browser decodes. */
  async #askVideo(): Promise<void> {
    const codecs = await this.#video;
    this.link?.post({ type: 'videoAsk', codecs });
  }

  /** The first open's or join's `audioAsk`, for an own link: the page's `canPlay()`. */
  async #askAudio(): Promise<void> {
    if (this.#playable === null || this.#audioAsked) return;
    const codec = await this.#playable;
    const can = codec !== null;
    if (this.#audioAsked) return;
    this.#audioAsked = true;
    this.#audio.asked = can;
    // An open or join that came before the answer (an element that opens as its page loads, as
    // the app's deep link does) made no context in its own task: it is made now, and the browser
    // may hold it suspended until a click into the desktop, which the details then say.
    // With one made already, this resumes it where the browser lets it.
    this.#audio.ensure();
    this.link?.post({ type: 'audioAsk', asked: can, aac: codec === 'aac' });
  }

  /** Recomputes the details; the `details` event when a member changed. Runs on every present,
   * so it compares the members before it builds anything. */
  #detailsChanged(): void {
    const s = this.state;
    const open = s?.status === 'open' && s.desktop === true;
    const egress = open ? this.#view.currentEgress() : null;
    const reason = egress === 'v' ? this.#view.lastStill() : null;
    const still = reason === 'budget' || reason === 'behind' ? reason : null;
    const size = open ? this.#size : null;
    const scale = this.#resizesSent.at(-1)?.scale ?? this.#openRequest?.scale ?? 100;
    const choice = open ? this.#keyboardChoice : null;
    const sound = open ? this.#audio.state : 'none';
    const prev = this.#details;
    if (
      prev.egress === egress &&
      prev.still === still &&
      prev.display?.width === size?.width &&
      prev.display?.height === size?.height &&
      (size === null || prev.display?.scale === scale) &&
      prev.keyboard?.mode === choice?.mode &&
      prev.keyboard?.layout === choice?.layout &&
      prev.sound === sound
    ) {
      return;
    }
    const next: DesktopDetails = {
      egress,
      still,
      display: size === null ? null : { width: size.width, height: size.height, scale },
      keyboard: choice === null ? null : { mode: choice.mode, layout: choice.layout },
      sound,
    };
    this.#details = next;
    this.emit('details', next);
  }

  /** @internal Posts the desktop's `Open`, with its egress, size, keyboard and sound (unless
   * attachment `attach` was closed meanwhile). */
  async postOpen(target: string, protocol: 'vnc' | 'rdp', attach?: number): Promise<void> {
    const choice = this.#keyboardChoice;
    const request = this.#openRequest;
    this.#view.keyMode(choice?.mode === 'physical' ? 'scancode' : 'keysym');
    const size = request === null ? {} : { size: [request.width, request.height] as [number, number], scale: request.scale };
    const keyboard = choice?.layout ? { keyboard: choice.layout } : {};
    // An rdp desktop asks for passthrough in desktop mode, unless the host asked for an egress.
    // Only that open waits to hear what the display worker draws (its WebGL context and the
    // codecs, some 20 ms after it is made): a vnc desktop's egress is the same either way, and
    // its `Open` goes as soon as the page knows what it decodes.
    const asked = openEgress(this.#asked, protocol === 'rdp' && (await this.#inDesktopMode()), await this.#egress, protocol);
    if (attach !== undefined && !this.current(attach)) return;
    // An rdp target's sound: the worker asks for it if the page can play it.
    await this.#askAudio();
    await this.#askVideo();
    if (attach !== undefined && !this.current(attach)) return;
    this.link?.post({ type: 'openDesktop', target, egress: asked, ...size, ...keyboard, ...(protocol === 'rdp' ? { audio: true } : {}) });
    // A passthrough desktop of the size this page asks for comes on the WebGL canvas at that
    // size, unless its host gives another: the canvas is shown and takes the size now (the
    // `Open` is on its way), a host's sign-in ahead of the first picture, which then waits for
    // no layout of the page's.
    if (asked === 'passthrough' && request !== null) {
      const ahead: ToDisplay = { type: 'size', width: request.width, height: request.height, gl: true };
      this.#display?.postMessage(ahead);
      this.#view.sizeAhead(request.width, request.height, true);
    }
  }

  /** @internal A join begins: it never owns the desktop's size, and types
   * translated, with no lock states. */
  joining(): void {
    this.#ownsOpen = false;
    this.#cssSized = false;
    this.#openRequest = null;
    this.#resizesSent.length = 0;
    this.#resizer.opened(null);
    this.#view.keyMode('keysym');
    this.#view.syncLocks(false);
    this.#keyboardChoice = null;
    // At load there is no click: the context starts suspended until one. (A join may be of a
    // desktop that has sound, whatever this session opened before.)
    this.#audio.soundless = false;
    this.#audio.ensure();
  }

  /** @internal The session's state, applied: the
   * clipboard and the sound end with the desktop, and its size is no one's once it ends. */
  attached(state: SessionState): void {
    const desktopOpen = state.status === 'open' && state.desktop === true;
    if (!desktopOpen) this.#clipboard.end();
    if (!desktopOpen) this.#audio.end();
  }

  /** @internal The size's owner, after the session's state. */
  sized(state: SessionState): void {
    if (!sessionBusy(state.status)) this.#ownsOpen = false;
    this.follow();
  }

  /** @internal A change of the box, of the ratio, or of the session: the owner's canvas
   * takes the display factor, and its request goes to the requester; any other shows k = 1. */
  follow(): void {
    // The box a fitted desktop fits in: the container's, whole (no scroll bar shows once it fits).
    const box = this.container.getBoundingClientRect();
    this.#view.fitBox(box.width, box.height);
    const s = this.state;
    const owner = this.#ownsOpen && s?.status === 'open' && s.desktop === true;
    this.#resizer.owner(owner);
    if (!owner) {
      this.#view.displayFactor(1);
      return;
    }
    // A hidden container (a background tab) measures 0 × 0: it asks for nothing.
    if (!this.visible || this.unmeasurable()) return;
    const request = this.measure();
    this.#view.displayFactor(request.k);
    this.#resizer.measured(request);
  }

  /** @internal The connection's state: its transport, for the sound's hook. */
  netState(net: NetState): void {
    this.#transport = net.transport;
  }

  /** @internal What was copied on the target, for the controller alone: a text, or a rich
   * copy's every format. */
  received(clip: ClipboardFormats): void {
    if (!this.controlling()) return;
    this.#pasted.copiedThere(clip);
    if (isRich(clip)) this.#clipboard.receivedRich(clip);
    else if (clip.text !== undefined) this.#clipboard.received(clip.text);
  }

  /** @internal A `Pointer` the net worker sent. */
  pointerSent(sent: PointerSent): void {
    this.#pointersSent.push(sent);
    if (this.#pointersSent.length > POINTERS_KEPT) this.#pointersSent.splice(0, this.#pointersSent.length - POINTERS_KEPT);
  }

  // --- An own link's messages (an embedder's session).

  /** @internal */
  protected override message(m: FromWorker): void {
    switch (m.type) {
      case 'desktopClipboard':
        this.received(m.clip);
        break;
      case 'cursor':
        this.#view.cursor(m.cursor);
        break;
      case 'cursorPosition':
        this.#view.remotePointer(m.x, m.y);
        break;
      case 'act':
        this.#view.act(m.act);
        break;
      case 'audio':
        this.#audio.net(m.stats, m.first);
        break;
      case 'audioAsked':
        if (!m.asked) this.#audio.asked = false;
        break;
      case 'pointerSent':
        this.pointerSent(m.sent);
        break;
    }
  }

  /** @internal */
  protected override netChanged(net: NetState): void {
    this.netState(net);
  }

  /** @internal */
  protected override sessionChanged(state: SessionState, prev: SessionState | null): void {
    if (this.wrongKind(state, true)) return;
    if (state.status === 'open' && prev?.status !== 'open' && state.desktop === true) this.#view.begin();
    this.attached(state);
    if (!(state.status === 'open' && state.desktop === true && state.role === 'controller')) this.leaveFullscreen();
    this.sized(state);
    this.#view.controlling(this.controlling());
    // Marks end with the session, and while it is resumed: the server sends them again after.
    this.#view.marks(state.status === 'open' ? (state.marks ?? null) : null);
    this.container.classList.toggle('watch', state.lease !== undefined);
    this.#detailsChanged();
  }

  /** The session's own notice (a paste too large, …): the `notice` event. */
  #ownNotice(kind: string, action: string, detail: string | undefined): void {
    this.notice(kind, action, detail);
  }

  /** @internal */
  protected override visibilityChanged(visible: boolean): void {
    this.#lifecycle.hostHidden(!visible);
    if (visible) this.follow();
  }

  /** @internal */
  protected override disposeScreen(): void {
    this.#view.dispose();
    this.#audio.dispose();
    this.#display?.terminate();
    for (const c of this.#codecs) c.terminate();
    this.container.replaceChildren();
  }

  // --- The desktop's insides.

  /** A paste to the desktop: channel 6's `Text`, or a `Rich` with a format beyond
   * text (the rich clipboard), counted. */
  #sendClipboard(clip: ClipboardFormats): void {
    if (isRich(clip)) this.link?.post({ type: 'clipboardRich', clip });
    else if (clip.text !== undefined) this.link?.post({ type: 'clipboardText', text: clip.text });
    else return;
    this.#clipboard.sent(isRich(clip));
  }

  /** Whether the session is in desktop mode: the WASM codecs and WebGL2. */
  async #inDesktopMode(): Promise<boolean> {
    await this.#modeKnown;
    await this.#video;
    return desktopMode(this.#mode);
  }

  /** @internal Asks the display worker what it answers with `answer`: a look, or the test hook's
   * `snapshot`, `rgb` and `replay`. */
  askDisplay<T>(ask: (id: number) => ToDisplay, transfer?: Transferable[]): Promise<T> {
    return new Promise<T>((resolve) => {
      this.#displayReplies.set(++this.#asks, resolve);
      this.toDisplay(ask(this.#asks), transfer);
    });
  }

  /** The page's lifecycle: hidden stops presenting, away (hidden
   * for 60 s) closes the video decoder, and the gateway hears each change. */
  #lifecycleAction(action: LifecycleAction): void {
    const player = this.#player;
    if (player !== null) {
      // The desktop player's page: hidden pauses the player; the worker's presenting is
      // the player's, so a seek isn't toggled under it.
      if (action.type === 'presenting' && !action.on) player.hidden();
      return;
    }
    switch (action.type) {
      case 'visibility':
        this.link?.post({ type: 'visibility', state: action.state });
        break;
      case 'lost':
        this.#lostSent += 1;
        this.link?.post({ type: 'lost' });
        break;
      default:
        // `presenting`, `presentNow` and `closeDecoder`: the display worker's, as they are.
        this.toDisplay(action);
    }
  }

  #surfaceChanged(width: number, height: number): void {
    if (this.#size?.width === width && this.#size?.height === height) return;
    this.#size = { width, height };
    this.emit('resize', this.#size);
    this.#detailsChanged();
  }

  #fromDisplay(m: FromDisplay): void {
    const view = this.#view;
    if (m.type === 'presenting') {
      this.#presentingTaken = { on: m.on, frames: (this.#player ?? view).stats().frames };
      return;
    }
    if (this.#player !== null && this.#player.take(m)) return;
    switch (m.type) {
      case 'epoch':
        view.epoch(m.epoch);
        this.#lifecycle.recovered();
        break;
      case 'surface':
        view.surface(m.width, m.height, m.gl === true);
        this.#surfaceChanged(m.width, m.height);
        // The size its next open's canvas starts at.
        if (this.#sized !== null && m.gl !== true) rememberSurface(this.#sized, m.width, m.height);
        break;
      case 'present':
        view.present(m.frame, m.at, m.refine, m.key);
        this.firstPicture();
        this.#detailsChanged();
        break;
      case 'egress':
        view.egress(m.egress, m.gl);
        this.#detailsChanged();
        break;
      // A still on the canvas, or one that didn't decode.
      case 'still':
        view.still(m.source, m.reason, m.width, m.height);
        this.firstPicture();
        this.#detailsChanged();
        break;
      case 'jpeg':
        view.jpeg();
        break;
      // The desktop's first picture as it is, on the canvas ahead of its stream's key frame.
      case 'screen':
        view.screen();
        this.firstPicture();
        this.#detailsChanged();
        break;
      case 'stillFailed':
        view.stillFailed();
        break;
      case 'video':
        view.video(m.stream);
        // A V stream that starts again: a later loss sends Lost again.
        this.#lifecycle.recovered();
        break;
      case 'answer':
        this.#displayReplies.get(m.id)?.(m.answer as never);
        this.#displayReplies.delete(m.id);
        break;
      case 'invalid':
        this.link?.post({ type: 'badDisplay', reason: m.reason });
        break;
      case 'gl':
        this.#mode.webgl2 = m.webgl2;
        this.#mode.renderer = m.renderer;
        this.#glKnown();
        break;
      case 'codecs':
        this.#mode.wasm = m.wasm;
        this.#mode.pool = m.pool;
        this.#codecsKnown();
        break;
      case 'passthrough':
        view.passthrough(m.stats);
        break;
      case 'lost':
        this.#lifecycle.lost();
        break;
    }
  }
}
