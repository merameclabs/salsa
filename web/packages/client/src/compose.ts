// The rules of a desktop's keyboard input, apart from the DOM: what
// the desktop's hidden text field does with a key, with composed text, with a paste and with the
// chords the page keeps for itself.
//
// - **Keys** go as before (keysym.ts, scancode.ts), with three exceptions: a composing key
//   (`isComposing`, or `keyCode` 229) sends nothing; a paste chord waits for its `paste` event; and
//   the escape chord gives the keyboard back to the page.
// - **Text** is the `data` of a `compositionend`, and of an `input` event that isn't composing and
//   isn't a composition's or a paste's (`insertCompositionText`, `insertFromComposition`,
//   `insertFromPaste`). Each piece is sent once, as keysym presses and releases by code point,
//   in physical mode too.
// - **A paste chord** (Ctrl/Cmd+V, Shift+Insert) isn't default-prevented, and its key isn't sent
//   yet. The `paste` event's text goes first, as the clipboard's `Text`; then the key. With no
//   `paste` event the key goes at its keyup, at the next key event or after `PASTE_KEY_WAIT_MS`,
//   whichever comes first: never lost, never twice. A `paste` with no chord before it (the
//   browser's menu) sends the text alone.
// - **A rich paste** (the rich clipboard): the `paste` event's `text/html` goes with its text, as
//   one `Rich`. Its `image/png` is read after the event, so from the paste to the image's bytes
//   (at most `PASTE_IMAGE_WAIT_MS`) every key event waits too, in order: the paste goes with
//   every format that came, then the chord's key, then the keys that waited. A format over the
//   wire's limit is left out, as the server leaves out one over the target's, and named in a
//   notice; the rest goes. Nothing left: nothing is sent.
// - **A copy chord** (Ctrl/Cmd+C or X, Ctrl+Insert) is sent like any key, and tells the clipboard
//   to take the desktop's next text (clipboard.ts).
// - **The escape chord** (Ctrl+Alt+Shift+Enter by default, by `code`; escape.ts): its key isn't sent, what is held is
//   released, and focus leaves the desktop.
//
// Chords are matched by `code`: Playwright, for one, names Ctrl+V's key `V`.

import { DEFAULT_CHORD, type EscapeChord, matchesChord } from './escape.ts';
import { textKeysyms } from './keysym.ts';
import type { Timers } from './pointer.ts';
import { type ClipboardFormats, isRich, pasteable } from './clipboard.ts';
import { MAX_CLIPBOARD_IMAGE, MAX_CLIPBOARD_TEXT } from './swp/clipboard.ts';
import { utf8Length } from './swp/message.ts';

/** How long a paste chord's key waits for its `paste` event. */
export const PASTE_KEY_WAIT_MS = 100;
/** How long a paste waits for its image's bytes, and the keys after it with it. */
export const PASTE_IMAGE_WAIT_MS = 1000;

/** A `paste` event's formats: its text and HTML at once, its image's bytes a moment later. */
export interface Pasted {
  text: string;
  html?: string;
  /** The `image/png`'s bytes, being read; null if there are none, or reading them failed. */
  png?: Promise<Uint8Array | null>;
}

/** What a key event carries that the rules read. */
export interface KeyLike {
  key: string;
  code: string;
  isComposing: boolean;
  /** 229 while an IME composes, in browsers that don't say `isComposing`. */
  keyCode?: number;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
  /** Caps Lock's and AltGr's states, where the event's `getModifierState` said them (unshifted.ts
   * reads them). */
  capsLock?: boolean;
  altGraph?: boolean;
}

/** The escape chord (by default Ctrl+Alt+Shift+Enter, with no Meta): the documented way out of the
 * session (WCAG 2.1.2), or the person's own (escape.ts). */
export function isEscapeChord(e: KeyLike, chord: EscapeChord = DEFAULT_CHORD): boolean {
  return matchesChord(chord, e);
}

/** The platform's shortcut modifier: Meta on an Apple platform, Control elsewhere. */
function shortcut(e: KeyLike, apple: boolean): boolean {
  return (apple ? e.metaKey : e.ctrlKey) && !e.altKey;
}

/** A paste chord: `KeyV` with Control (Meta on an Apple platform) and no Alt, or Shift+Insert. */
export function isPasteChord(e: KeyLike, apple: boolean): boolean {
  return (e.code === 'KeyV' && shortcut(e, apple)) || (e.code === 'Insert' && e.shiftKey && !e.ctrlKey);
}

/** A copy chord: `KeyC` or `KeyX` with Control (Meta on Apple) and no Alt, or Ctrl+Insert. */
export function isCopyChord(e: KeyLike, apple: boolean): boolean {
  return ((e.code === 'KeyC' || e.code === 'KeyX') && shortcut(e, apple)) || (e.code === 'Insert' && e.ctrlKey && !e.shiftKey);
}

/** Whether a clipboard text is over the wire's 1 MiB of UTF-8 (`MAX_CLIPBOARD_TEXT`). A UTF-16
 * unit is one to three UTF-8 bytes: most texts are decided by their length. */
export function tooLargeForClipboard(text: string): boolean {
  return text.length > MAX_CLIPBOARD_TEXT || (text.length * 3 > MAX_CLIPBOARD_TEXT && utf8Length(text) > MAX_CLIPBOARD_TEXT);
}

/** A clipboard format, as the notices and the audit name it. */
export type ClipFormat = 'text' | 'html' | 'image';

/** The notice `detail` of a refused `format` for `reason`: the reason alone for text,
 * `REASON:html` or `REASON:image` for the format beyond it (the edge's too). */
export function clipDetail(reason: string, format: ClipFormat): string {
  return format === 'text' ? reason : `${reason}:${format}`;
}

/** `clip` within the wire's limits (1 MiB of text or HTML, 8 MiB of image): the formats over
 * them are left out, and `tooLarge` names one of them (its text first, then its image, then its
 * HTML), or is null. */
export function withinLimits(clip: ClipboardFormats): { clip: ClipboardFormats; tooLarge: ClipFormat | null } {
  const out: { text?: string; html?: string; png?: Uint8Array } = {};
  const over: ClipFormat[] = [];
  if (clip.text !== undefined) {
    if (tooLargeForClipboard(clip.text)) over.push('text');
    else out.text = clip.text;
  }
  if (clip.png !== undefined) {
    if (clip.png.length > MAX_CLIPBOARD_IMAGE) over.push('image');
    else out.png = clip.png;
  }
  if (clip.html !== undefined) {
    if (tooLargeForClipboard(clip.html)) over.push('html');
    else out.html = clip.html;
  }
  return { clip: out, tooLarge: over[0] ?? null };
}

/** What the rules send, and ask of the page. */
export interface ComposeOutputs {
  /** A key, in the session's mode: true if it was sent (its default is then prevented). */
  key(e: KeyLike, down: boolean): boolean;
  /** A keysym of composed text. */
  keysym(keysym: number, down: boolean): void;
  /** The local clipboard's formats, for the target: its text, and its HTML and image if it has
   * them. */
  clipboard(clip: ClipboardFormats): void;
  /** A format of the local clipboard is over its limit (1 MiB of text or HTML, 8 MiB of
   * image): it was left out, and the rest (if any) sent. */
  clipboardTooLarge(format: ClipFormat): void;
  /** A copy chord went: the local clipboard takes the desktop's next text. */
  copyChord(): void;
  /** Release every held key. */
  release(): void;
  /** The escape chord: move focus out of the desktop. */
  escape(): void;
}

/** An `input` event, as the rules read it. */
export interface InputLike {
  data: string | null;
  inputType: string;
  isComposing: boolean;
}

/** The input types whose text comes another way: a composition's at `compositionend`, and a
 * paste's as the clipboard's `Text`. */
const NOT_TEXT = ['insertComposition', 'insertFromComposition', 'insertFromPaste'];

export class Composer {
  readonly #out: ComposeOutputs;
  readonly #timers: Timers;
  readonly #apple: boolean;
  /** The escape chord now: the session's, which may change while it is open. */
  readonly #chord: () => EscapeChord;
  /** A paste chord's keydown, waiting for its `paste` event, and its timer. */
  #pasteKey: { e: KeyLike; timer: unknown } | null = null;
  /** A paste whose image is being read: the key events since, in order, and its timer. */
  #reading: { events: { e: KeyLike | null; down: boolean }[]; timer: unknown; done: () => void } | null = null;

  constructor(out: ComposeOutputs, timers: Timers, apple: boolean, chord: () => EscapeChord = () => DEFAULT_CHORD) {
    this.#out = out;
    this.#timers = timers;
    this.#apple = apple;
    this.#chord = chord;
  }

  /** A keydown: true if its default must be prevented. */
  keydown(e: KeyLike): boolean {
    if (this.#reading !== null) {
      this.#reading.events.push({ e: snapshot(e), down: true });
      return true;
    }
    // A paste chord's key that got no paste event goes now, before the next key.
    this.#sendPasteKey();
    if (isEscapeChord(e, this.#chord())) {
      this.#out.release();
      this.#out.escape();
      return true;
    }
    if (e.isComposing || e.keyCode === 229) return false;
    if (isPasteChord(e, this.#apple)) {
      const timer = this.#timers.setTimeout(() => this.#sendPasteKey(), PASTE_KEY_WAIT_MS);
      this.#pasteKey = { e: snapshot(e), timer };
      return false;
    }
    const sent = this.#out.key(e, true);
    if (isCopyChord(e, this.#apple)) this.#out.copyChord();
    return sent;
  }

  /** A keyup: true if its default must be prevented. */
  keyup(e: KeyLike): boolean {
    if (this.#reading !== null) {
      this.#reading.events.push({ e: snapshot(e), down: false });
      return true;
    }
    this.#sendPasteKey();
    return this.#out.key(e, false);
  }

  /** A `paste` event's formats (the caller prevents its default): the text and HTML, and the
   * image once it is read, then the chord's key if one waits. A paste while another's image is
   * read waits behind it. */
  paste(pasted: Pasted | string): void {
    const p: Pasted = typeof pasted === 'string' ? { text: pasted } : pasted;
    if (this.#reading !== null) {
      // Rare (two pastes within the read): the second goes after the first's keys.
      const first = this.#reading;
      const done = first.done;
      first.done = () => {
        done();
        this.paste(p);
      };
      return;
    }
    const { png: image, ...formats } = p;
    if (image === undefined) {
      this.#send(formats);
      this.#sendPasteKey();
      return;
    }
    let settled = false;
    const finish = (png: Uint8Array | null) => {
      if (settled) return;
      settled = true;
      const reading = this.#reading;
      this.#reading = null;
      if (reading !== null) this.#timers.clearTimeout(reading.timer);
      this.#send(png === null ? formats : { ...formats, png });
      this.#sendPasteKey();
      for (const { e, down } of reading?.events ?? []) {
        if (e === null) this.blur();
        else if (down) this.keydown(e);
        else this.keyup(e);
      }
      reading?.done();
    };
    const timer = this.#timers.setTimeout(() => finish(null), PASTE_IMAGE_WAIT_MS);
    this.#reading = { events: [], timer, done: () => {} };
    // The chord's key waits with the image, whatever its own timer says.
    if (this.#pasteKey !== null) this.#timers.clearTimeout(this.#pasteKey.timer);
    image.then(finish, () => finish(null));
  }

  /** A paste that the page takes care of itself (files): the chord's key isn't sent. */
  pasteTaken(): void {
    if (this.#pasteKey === null) return;
    this.#timers.clearTimeout(this.#pasteKey.timer);
    this.#pasteKey = null;
  }

  /** Sends a paste's formats that are there (an image only if it is a PNG, as the wire takes
   * none other) and within their limits; one over its limit is left out and named. */
  #send(pasted: ClipboardFormats): void {
    const { clip, tooLarge } = withinLimits(pasteable(pasted));
    if (clip.text !== undefined || isRich(clip)) this.#out.clipboard(clip);
    if (tooLarge !== null) this.#out.clipboardTooLarge(tooLarge);
  }

  /** An `input` event: its text, unless it is a composition's or a paste's. */
  input(e: InputLike): void {
    if (e.isComposing || e.data === null || NOT_TEXT.some((t) => e.inputType.startsWith(t))) return;
    this.#text(e.data);
  }

  /** A composition ended with this text. */
  compositionend(data: string): void {
    this.#text(data);
  }

  /** The text field lost focus: a waiting paste key goes, then everything held is released. */
  blur(): void {
    if (this.#reading !== null) {
      this.#reading.events.push({ e: null, down: false });
      return;
    }
    this.#sendPasteKey();
    this.#out.release();
  }

  #text(text: string): void {
    for (const keysym of textKeysyms(text)) {
      this.#out.keysym(keysym, true);
      this.#out.keysym(keysym, false);
    }
  }

  /** Sends a waiting paste chord's key: once. */
  #sendPasteKey(): void {
    const waiting = this.#pasteKey;
    if (waiting === null) return;
    this.#pasteKey = null;
    this.#timers.clearTimeout(waiting.timer);
    this.#out.key(waiting.e, true);
  }
}

/** A key event's fields, kept past the event. */
function snapshot(e: KeyLike): KeyLike {
  const { key, code, ctrlKey, altKey, shiftKey, metaKey, capsLock, altGraph } = e;
  return {
    key,
    code,
    isComposing: false,
    ctrlKey,
    altKey,
    shiftKey,
    metaKey,
    ...(capsLock === undefined ? {} : { capsLock }),
    ...(altGraph === undefined ? {} : { altGraph }),
  };
}
