// A terminal's file transfers (embed-terminal-files): what `<salsa-terminal>`'s `upload()` and
// `download()` start, over the host's `FileSource` (`files`), each a transfer the element tells its
// host of with `salsa-transfer` at every change.
//
// - **Each transfer** waits (behind the server's `MAX_TRANSFERS` at once in a session), goes (with
//   its bytes moved and in all), then ends: `done` (a download with its file as a `Blob`; an
//   upload with the target's absolute path), `failed` (with Salsa's `code` and its reason) or
//   `cancelled` (its `cancel()`, or the element's removal).

import type { ErrorDetail, FileSource } from '@salsa/client';

/** @deprecated A file has no largest size. What was the most one transfer moved, for a host that still
 * reads it. */
export const MAX_FILE_BYTES = 1024 * 1024 * 1024;
/** The most transfers going at once in a session: the server's `MAX_TRANSFERS`. */
export const MAX_TRANSFERS = 4;

/** Where a transfer is: waiting for room, going, or ended (`done`, `failed`, `cancelled`). */
export type TransferState = 'waiting' | 'going' | 'done' | 'failed' | 'cancelled';

/** A transfer, as `salsa-transfer` says it at each change and its `ended` resolves to. */
export interface TransferDetail {
  /** The element's own number for it, from 1. */
  readonly id: number;
  readonly direction: 'upload' | 'download';
  /** The session whose target it moves a file of. */
  readonly session: string;
  /** The path on the target, as asked; once an upload is done, its absolute path. */
  readonly path: string;
  readonly state: TransferState;
  /** The bytes moved so far. */
  readonly done: number;
  /** The bytes in all: an upload's file's size, a download's once the target has said it. */
  readonly total: number;
  /** Why it failed: Salsa's (or the source's) `code`, and its reason in words; else null. */
  readonly error: ErrorDetail | null;
  /** A done download's bytes, for the host to save or show; else null. */
  readonly file: Blob | null;
}

/** A transfer under way: its number, its end, and how to stop it. */
export interface FileTransfer {
  readonly id: number;
  /** Resolves at its end, whatever it is: never rejects. */
  readonly ended: Promise<TransferDetail>;
  /** Stops it: a waiting one at once, a going one on the target too. Nothing once it ended. */
  cancel(): void;
}

/** What a source's error says: its `code` (else `file_source`) and its reason. */
export function errorOf(e: unknown): ErrorDetail {
  const err = (typeof e === 'object' && e !== null ? e : {}) as { code?: unknown; detail?: unknown; message?: unknown };
  const code = typeof err.code === 'string' && err.code !== '' ? err.code : 'file_source';
  const message =
    typeof err.detail === 'string' && err.detail !== '' ? err.detail : typeof err.message === 'string' && err.message !== '' ? err.message : String(e);
  return { code, message };
}

/** One transfer's work, given a signal and a way to say its bytes: where the file is, and a
 * download's bytes. */
type Work = (signal: AbortSignal, progress: (done: number, total: number) => void) => Promise<{ path: string; file: Blob | null }>;

/** A terminal element's transfers: at most `MAX_TRANSFERS` going, the rest waiting in order. */
export class Transfers {
  #next = 1;
  /** Those that haven't ended, in order: `start` is null once it goes. */
  readonly #live = new Map<number, { start: (() => void) | null; readonly cancel: () => void }>();
  readonly #tell: (detail: TransferDetail) => void;

  /** `tell` hears each transfer at every change. */
  constructor(tell: (detail: TransferDetail) => void) {
    this.#tell = tell;
  }

  /** Uploads `file` to `path` of `session`'s target, through `source`. */
  upload(source: FileSource, session: string, file: Blob, path: string): FileTransfer {
    const size = file.size;
    return this.#add('upload', session, path, size, async (signal, progress) => {
      const put = await source.upload({ session, path, file, progress }, signal);
      return { path: put.path, file: null };
    });
  }

  /** Downloads `path` of `session`'s target, through `source`. */
  download(source: FileSource, session: string, path: string): FileTransfer {
    return this.#add('download', session, path, 0, async (signal, progress) => {
      const response = await source.download({ session, path }, signal);
      const total = Number(response.headers.get('Content-Length') ?? 0) || 0;
      progress(0, total);
      const pieces: Uint8Array[] = [];
      let got = 0;
      const reader = response.body?.getReader();
      if (reader !== undefined) {
        for (;;) {
          const { done, value } = await reader.read();
          if (done) break;
          pieces.push(value);
          got += value.byteLength;
          progress(got, Math.max(total, got));
        }
      }
      return { path, file: new Blob(pieces as BlobPart[]) };
    });
  }

  /** Cancels every transfer that hasn't ended, the waiting ones first: the element's removal. */
  cancelAll(): void {
    for (const { cancel } of [...this.#live.values()].toReversed()) cancel();
  }

  #add(direction: TransferDetail['direction'], session: string, path: string, total: number, work: Work): FileTransfer {
    const id = this.#next++;
    let detail: TransferDetail = { id, direction, session, path, state: 'waiting', done: 0, total, error: null, file: null };
    const set = (change: Partial<TransferDetail>) => {
      detail = { ...detail, ...change };
      this.#tell(detail);
    };
    let end!: (detail: TransferDetail) => void;
    const ended = new Promise<TransferDetail>((resolve) => {
      end = resolve;
    });
    const abort = new AbortController();
    const finish = (change: Partial<TransferDetail>) => {
      if (!this.#live.delete(id)) return;
      set(change);
      end(detail);
      this.#fill();
    };
    const start = () => {
      set({ state: 'going' });
      const progress = (done: number, all: number) => {
        if (this.#live.has(id)) set({ done, total: all });
      };
      work(abort.signal, progress).then(
        (got) => finish({ state: 'done', path: got.path, file: got.file, done: got.file?.size ?? detail.total }),
        (e: unknown) => finish(e instanceof DOMException && e.name === 'AbortError' ? { state: 'cancelled' } : { state: 'failed', error: errorOf(e) }),
      );
    };
    // The source may not end at once: the transfer is cancelled as soon as it is asked to be.
    const cancel = () => {
      abort.abort();
      finish({ state: 'cancelled' });
    };
    this.#live.set(id, { start, cancel });
    this.#tell(detail);
    this.#fill();
    return { id, ended, cancel };
  }

  /** Starts the first waiting ones, while there is room. */
  #fill(): void {
    let going = 0;
    for (const each of this.#live.values()) {
      if (going++ >= MAX_TRANSFERS) return;
      const { start } = each;
      each.start = null;
      start?.();
    }
  }
}
