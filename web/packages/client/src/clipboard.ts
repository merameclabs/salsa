// A desktop's text on its way to the local clipboard, with the clipboard
// API and the clock injected.
//
// - **A copy chord** asks the browser to write a promise (a Promise-valued `ClipboardItem`),
//   inside the keystroke's own handler, where the browser allows it. The promise resolves with the
//   desktop's next `Text`, and rejects after `COPY_WAIT_MS`: a copy that copied nothing leaves the
//   local clipboard as it was. A new copy chord replaces one that waits.
// - **A `Text` with no promise waiting** (a copy from the desktop's own menu, or a selection) is
//   written directly. Where the browser refuses the write, a toast offers the text: its button
//   writes the newest one, in a click.
// - **A rich copy** (the rich clipboard: HTML or an image beside the text) is written with every
//   format it brought, in one `ClipboardItem`. A copy chord's promise names `text/plain` alone (its
//   types are fixed before the copy comes), so a rich copy ends the promise's wait (the promise
//   rejects, and the local clipboard keeps what it had for an instant) and is written directly,
//   within the chord's user activation; where the browser refuses, the toast offers it, and its
//   button writes every format.
// - The text is kept only while a promise or the toast needs it, and nothing here logs it.

import type { Timers } from './pointer.ts';
import { isPng } from './swp/clipboard.ts';

/** How long a copy chord waits for the desktop's text. */
export const COPY_WAIT_MS = 2000;

/** One copy's formats (the rich clipboard): each optional, at least one present. */
export interface ClipboardFormats {
  readonly text?: string;
  readonly html?: string;
  /** A PNG. */
  readonly png?: Uint8Array;
}

/** Whether `clip` has a format beyond text. */
export function isRich(clip: ClipboardFormats): boolean {
  return clip.html !== undefined || clip.png !== undefined;
}

/** The formats `clip` has, as the audit names them: `text`, `html`, `image`. */
export function formatsOf(clip: ClipboardFormats): string[] {
  const out: string[] = [];
  if (clip.text !== undefined) out.push('text');
  if (clip.html !== undefined) out.push('html');
  if (clip.png !== undefined) out.push('image');
  return out;
}

/** `content`'s formats as the wire takes them, from a host's `paste()`: each text a string that
 * isn't empty, and the image a PNG's bytes; anything else is left out. */
export function pasteable(content: ClipboardFormats): ClipboardFormats {
  const out: { text?: string; html?: string; png?: Uint8Array } = {};
  if (typeof content.text === 'string' && content.text !== '') out.text = content.text;
  if (typeof content.html === 'string' && content.html !== '') out.html = content.html;
  if (content.png instanceof Uint8Array && isPng(content.png)) out.png = content.png;
  return out;
}

/** The MIME types and data of a `ClipboardItem` with every format of `clip`. */
export function clipboardItemData(clip: ClipboardFormats): Record<string, Blob> {
  const data: Record<string, Blob> = {};
  if (clip.text !== undefined) data['text/plain'] = new Blob([clip.text], { type: 'text/plain' });
  if (clip.html !== undefined) data['text/html'] = new Blob([clip.html], { type: 'text/html' });
  if (clip.png !== undefined) data['image/png'] = new Blob([clip.png as Uint8Array<ArrayBuffer>], { type: 'image/png' });
  return data;
}

/** The clipboard, as the rules use it. */
export interface ClipboardApi {
  /** `navigator.clipboard.writeText`. */
  writeText(text: string): Promise<void>;
  /** `navigator.clipboard.write` of one `text/plain` item whose value is `text`: it settles
   * once the promise has, and rejects if the promise does or the browser refuses. */
  writePromised(text: Promise<string>): Promise<void>;
  /** `navigator.clipboard.write` of one item with every format of `clip` (a rich copy). */
  write(clip: ClipboardFormats): Promise<void>;
}

/** What the test hook's `desktopClipboard()` gives. */
export interface ClipboardStats {
  /** Texts sent to the target. */
  sent: number;
  /** Texts received from the target. */
  received: number;
  /** Writes to the local clipboard that worked. */
  written: number;
  /** How many of them went through a copy chord's promise. */
  promised: number;
  /** Writes the browser refused. */
  failed: number;
  /** Whether the toast shows. */
  toast: boolean;
  /** Of `sent` and `received`, those with a format beyond text (the rich clipboard). */
  richSent: number;
  richReceived: number;
}

/** A copy chord's promise, until the desktop's text or the timeout. */
interface Waiting {
  resolve(text: string): void;
  reject(reason: Error): void;
  timer: unknown;
  /** The text it resolved with, kept until the write settles. */
  text: string | null;
}

export class DesktopClipboard {
  readonly #api: ClipboardApi;
  readonly #timers: Timers;
  readonly #showToast: (show: boolean) => void;
  #waiting: Waiting | null = null;
  /** What the toast offers: a text, or a rich copy's every format. */
  #offered: string | ClipboardFormats | null = null;
  #stats: ClipboardStats = { sent: 0, received: 0, written: 0, promised: 0, failed: 0, toast: false, richSent: 0, richReceived: 0 };

  constructor(api: ClipboardApi, timers: Timers, showToast: (show: boolean) => void) {
    this.#api = api;
    this.#timers = timers;
    this.#showToast = showToast;
  }

  /** A text went to the target; `rich`, with a format beyond it. */
  sent(rich = false): void {
    this.#stats.sent += 1;
    if (rich) this.#stats.richSent += 1;
  }

  /** A copy chord, in its key event's handler: the local clipboard takes the desktop's next
   * text, if one comes within `COPY_WAIT_MS`. */
  copyChord(): void {
    this.#abandon('replaced by a newer copy');
    const waiting: Waiting = { resolve: () => {}, reject: () => {}, timer: undefined, text: null };
    const text = new Promise<string>((resolve, reject) => {
      waiting.resolve = resolve;
      waiting.reject = reject;
    });
    waiting.timer = this.#timers.setTimeout(() => {
      if (this.#waiting === waiting) this.#abandon('the desktop copied nothing');
    }, COPY_WAIT_MS);
    this.#waiting = waiting;
    this.#api.writePromised(text).then(
      () => {
        this.#stats.written += 1;
        this.#stats.promised += 1;
        this.#offer(null);
      },
      () => {
        if (waiting.text !== null) {
          // The browser refused a text that did come: the toast offers it.
          this.#stats.failed += 1;
          this.#offer(waiting.text);
        } else if (this.#waiting === waiting) {
          // Refused before any text came: the next one goes the direct way.
          this.#abandon('the browser refused the write');
        }
      },
    );
  }

  /** A rich copy from the target (a `Rich`): written with every format, directly, as a chord's
   * promise can't carry them; the toast where the browser refuses. */
  receivedRich(clip: ClipboardFormats): void {
    this.#stats.received += 1;
    this.#stats.richReceived += 1;
    this.#abandon('the desktop copied more than text');
    this.#write(clip);
  }

  /** A `Text` from the target. */
  received(text: string): void {
    this.#stats.received += 1;
    const waiting = this.#waiting;
    if (waiting !== null) {
      this.#waiting = null;
      this.#timers.clearTimeout(waiting.timer);
      waiting.text = text;
      waiting.resolve(text);
      return;
    }
    this.#api.writeText(text).then(
      () => {
        this.#stats.written += 1;
        this.#offer(null);
      },
      () => {
        this.#stats.failed += 1;
        this.#offer(text);
      },
    );
  }

  /** The toast's copy button, in its click: writes the newest copy, then the toast hides. */
  toastCopy(): void {
    const offered = this.#offered;
    if (offered === null) return;
    const writing = typeof offered === 'string' ? this.#api.writeText(offered) : this.#api.write(offered);
    writing.then(
      () => {
        this.#stats.written += 1;
        if (this.#offered === offered) this.#offer(null);
      },
      () => {
        this.#stats.failed += 1;
      },
    );
  }

  /** Writes a rich copy directly; the toast offers it where the browser refuses. */
  #write(clip: ClipboardFormats): void {
    this.#api.write(clip).then(
      () => {
        this.#stats.written += 1;
        this.#offer(null);
      },
      () => {
        this.#stats.failed += 1;
        this.#offer(clip);
      },
    );
  }

  /** The toast's dismiss button: the text is dropped. */
  toastDismiss(): void {
    this.#offer(null);
  }

  /** The session ended: nothing waits, the toast hides, and the text is dropped. */
  end(): void {
    this.#abandon('the session ended');
    this.#offer(null);
  }

  stats(): ClipboardStats {
    return { ...this.#stats };
  }

  /** Shows the toast with `offered`, the newest; or hides it and drops what it offered. */
  #offer(offered: string | ClipboardFormats | null): void {
    this.#offered = offered;
    const show = offered !== null;
    if (show !== this.#stats.toast) {
      this.#stats.toast = show;
      this.#showToast(show);
    }
  }

  /** Rejects a waiting promise: its write fails, and the local clipboard keeps what it had. */
  #abandon(why: string): void {
    const waiting = this.#waiting;
    if (waiting === null) return;
    this.#waiting = null;
    this.#timers.clearTimeout(waiting.timer);
    waiting.reject(new Error(why));
  }
}
