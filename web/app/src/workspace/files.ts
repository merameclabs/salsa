// A person's file transfers in their terminal session: the session menu's
// Upload a file… and Download a file…, and a file dropped on the terminal, through the terminal
// element's own `upload()` and `download()` (embed-terminal-files), whose file source here is the
// session's own operations (`session_file_upload`, `session_file_download`) with the person's
// sign-in: an upload's progress is what @salsa/api's transport says has gone, a download's what the
// element has read.
//
// - **Paths** are the target's: a folder left empty is the account's home folder, as a path that
//   isn't absolute is. A dropped file goes to the folder the tab's dialog last named.
// - **Each transfer** is a row of the session's transfers, from the element's `salsa-transfer`:
//   waiting (behind the server's 4 at once), going (with its progress and Cancel), then done,
//   failed or cancelled, until it is dismissed. A failure says the server's reason (`detail`): a
//   target with transfers off says which. A file over 1 GiB fails at once, unsent.
// - **The target's setting** (`TargetDetail.files`) says what the session menu offers and whether a
//   drop uploads: what it doesn't allow isn't offered.

import { ApiError, type TargetDetail } from '@salsa/api';
import type { FileSource } from '@salsa/client';
import type { TransferDetail } from '@salsa/elements';

import { api } from '../api.ts';

/** A target's file transfers, as `target_get` says them. */
export type FilesMode = TargetDetail['files'];

/** Whether `mode` allows `direction`. */
export function allows(mode: FilesMode, direction: 'upload' | 'download'): boolean {
  return mode === 'both' || mode === direction;
}

/** A transfer's state, as its row shows it. */
export type TransferState =
  | { readonly kind: 'waiting' }
  | { readonly kind: 'going'; readonly done: number; readonly total: number }
  | { readonly kind: 'done'; readonly path: string }
  | { readonly kind: 'failed'; readonly message: string }
  | { readonly kind: 'cancelled' };

export interface Transfer {
  readonly id: number;
  readonly direction: 'upload' | 'download';
  /** The file's name, as the row names it. */
  readonly name: string;
  readonly state: TransferState;
}

/** Where an upload of `name` into `folder` goes: the name alone (the home folder) for an empty
 * folder, else the folder and the name with one slash between. */
export function uploadPath(folder: string, name: string): string {
  const f = folder.trim();
  if (f === '') return name;
  return f.endsWith('/') ? `${f}${name}` : `${f}/${name}`;
}

/** The last part of a path: what a downloaded file is saved as. */
export function baseName(path: string): string {
  const parts = path.split('/').filter((p) => p !== '');
  return parts.at(-1) ?? 'file';
}

/** A whole percentage of `done` of `total`; 100 for an empty file. */
export function percent(done: number, total: number): number {
  if (total <= 0) return 100;
  return Math.min(100, Math.floor((done * 100) / total));
}

/** Why a call failed: the server's words (`detail`), which say what refused it; else `fallback`. */
export function reasonOf(e: unknown, fallback: string): string {
  return e instanceof ApiError && e.detail !== '' ? e.detail : fallback;
}

/** A refusal as the element keeps it: the server's `code`, and its reason in words. */
function refused(e: unknown, failed: string): unknown {
  if (e instanceof DOMException && e.name === 'AbortError') return e;
  const code = e instanceof ApiError ? e.code : 'network';
  return Object.assign(new Error(reasonOf(e, failed)), { code });
}

/** The terminal element's file source in the app: the session's own two operations, as the
 * signed-in person. `failed` is what a broken connection says. */
export function appFiles(failed: string): FileSource {
  return {
    upload: (r, signal) =>
      api.sessionFileUpload(r.session, { path: r.path }, r.file, { signal, progress: r.progress }).then(
        (put) => ({ path: put.path }),
        (e: unknown) => Promise.reject(refused(e, failed)),
      ),
    download: (r, signal) => api.sessionFileDownload(r.session, { path: r.path }, { signal }).catch((e: unknown) => Promise.reject(refused(e, failed))),
  };
}

/** A row of the element's transfer: its words come from its state, `failed` is what a broken
 * connection says, `tooLarge` what a file over the limit does. */
export function transferOf(d: TransferDetail, failed: string, tooLarge: string): Transfer {
  const name = baseName(d.path);
  const state: TransferState =
    d.state === 'waiting'
      ? { kind: 'waiting' }
      : d.state === 'going'
        ? { kind: 'going', done: d.done, total: d.total }
        : d.state === 'done'
          ? { kind: 'done', path: d.path }
          : d.state === 'cancelled'
            ? { kind: 'cancelled' }
            : { kind: 'failed', message: d.error?.code === 'too_large' ? tooLarge : d.error === null || d.error.code === 'file_source' ? failed : d.error.message };
  return { id: d.id, direction: d.direction, name, state };
}
