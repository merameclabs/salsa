// What a paste on a desktop sends while its clipboard holds something newer than this computer's: files
// the page put there, or what was copied there. What was copied last is what a paste should paste, but the page sees this computer's
// clipboard only as it is pasted, and sending it then replaces what is there. So:
//
// - After files of the page's, the first paste leaves them there: the person has just chosen them.
// - After a copy there, a paste leaves it while the keyboard has stayed on the desktop (nothing was
//   copied here since), or when this computer's clipboard has what it last had.
// - Each later paste of that same clipboard leaves it too. One with something new is sent, and so is
//   the text that was copied there, which this computer's clipboard took: it is the same.

import type { ClipboardFormats } from './clipboard.ts';
import type { FileMove } from './file-transfers.ts';

/** What tells one clipboard from another, kept in place of its content. */
function markOf(clip: ClipboardFormats): string {
  let hash = 0;
  for (const text of [clip.text ?? '', clip.html ?? '']) {
    for (let i = 0; i < text.length; i++) hash = (Math.imul(hash, 31) + text.charCodeAt(i)) | 0;
  }
  return [clip.text?.length, clip.html?.length, clip.png?.length, hash].join();
}

export class PasteFiles {
  /** The remote clipboard has something newer: what this computer's had then, if that is known;
   * whether the next paste's is that, whatever it is; and what was copied there, if it came here. */
  #held: { mark: string | null; old: boolean; readonly there: boolean; readonly copied: string | null } | null = null;
  /** What this computer's clipboard last had, as far as the page saw it. */
  #seen: string | null = null;

  /** The state each of the page's offers to the remote clipboard was last in, by its number. */
  readonly #states = new Map<number, FileMove['state']>();
  /** The offer that went there last. */
  #offer: number | null = null;

  /** The page's transfers, at each change of them. Every offer to the remote clipboard is queued
   * before it goes there, one that is tried again too, which keeps its number. */
  moved(list: readonly FileMove[]): void {
    for (const { id, state, direction, way } of list) {
      if (direction !== 'upload' || way !== 'clipboard') continue;
      const was = this.#states.get(id) ?? 'queued';
      this.#states.set(id, state);
      if (was === 'queued' && (state === 'waiting' || state === 'going' || state === 'done')) {
        this.#offer = id;
        this.#held = { mark: null, old: true, there: false, copied: null };
      } else if (id === this.#offer && (state === 'failed' || state === 'cancelled')) {
        this.#offer = null;
        // (What was copied there since is still the newest.)
        if (this.#held?.there === false) this.#held = null;
      }
    }
  }

  /** The page sent this computer's clipboard: nothing there is newer. */
  sent(): void {
    this.#held = null;
  }

  /** Something was copied on the remote computer: `clip`, or files. */
  copiedThere(clip?: ClipboardFormats): void {
    this.#held = { mark: this.#seen, old: true, there: true, copied: clip === undefined ? null : markOf(clip) };
  }

  /** The keyboard left the desktop, or the browser says so: something may be copied here now. */
  left(): void {
    if (this.#held?.there === true) this.#held.old = false;
  }

  /** Whether a paste of `clip` sends it. */
  sends(clip: ClipboardFormats): boolean {
    const mark = markOf(clip);
    this.#seen = mark;
    const held = this.#held;
    if (held === null || held.copied === mark) {
      this.#held = null;
      return true;
    }
    if (held.old) held.mark = mark;
    held.old = false;
    if (held.mark === mark) return false;
    this.#held = null;
    return true;
  }
}
