// A terminal's file transfers (embed-terminal-files): what `<salsa-terminal>`'s `upload()` and
// `download()` ask their host's `FileSource` for, and `fileGrantSource`, a source that moves each
// file with Salsa itself, with a file grant (`embed_files`) the host's backend asks for. No byte of
// a file goes through the host's backend: the page sends and reads it from Salsa's
// `session_file_upload` and `session_file_download`, from an origin `[embed] origins` lists (CORS).
// Salsa's own app has a source of its own, which calls the two operations with its sign-in.

import type { FilesAccess } from './file-transfers.ts';
import { failure, keptGrants } from './grants.ts';

/** An upload: `file` to `path` on the target of the terminal session `session`. */
export interface FileUploadRequest {
  readonly session: string;
  /** The path on the target; one that isn't absolute is in the session account's home folder. */
  readonly path: string;
  readonly file: Blob;
  /** Says how much of the file has gone: the source calls it as it sends. */
  readonly progress: (sent: number, total: number) => void;
}

/** A download: `path` on the target of the terminal session `session`. */
export interface FileDownloadRequest {
  readonly session: string;
  readonly path: string;
}

/** Where an uploaded file is: its absolute path on the target, as Salsa answers it. */
export interface FileUploaded {
  readonly path: string;
}

/**
 * The host's file source: moves one file of a terminal session's target. `upload` resolves once
 * the file is in place; `download` to the response whose body is the file, its size as
 * `Content-Length`. A refusal rejects, best with an error whose `code` is Salsa's and whose
 * `detail` (else `message`) says why, in words a person reads. `signal` aborts the transfer: the
 * transfer's `cancel()`.
 */
export interface FileSource {
  upload(request: FileUploadRequest, signal: AbortSignal): Promise<FileUploaded>;
  download(request: FileDownloadRequest, signal: AbortSignal): Promise<Response>;
}

/** A file grant, as Salsa's `embed_files` answers it: what the host's backend hands its page. */
export interface FileGrant {
  /** The grant: a bearer secret for the one session's files. Never log it. */
  readonly grant: string;
  /** The session whose files it moves. */
  readonly session: string;
  /** The session's file under Salsa's API, `https://SALSA/api/v1/live-sessions/ID/file`. */
  readonly url: string;
  /** When the grant stops being accepted (RFC 3339). */
  readonly expires_at: string;
}

/** The host's grant source: asks its backend for a file grant for `session`, which asks Salsa's
 * `embed_files`. A refusal rejects, best with an error whose `code` is Salsa's. */
export type FileGrantSource = (request: { readonly session: string }, signal: AbortSignal) => Promise<FileGrant>;

/** An embedder's page's access to its sessions' files (`FileMoves`), with a file grant from
 * `grants`, asked for again near its end. */
export function fileGrantAccess(grants: FileGrantSource): FilesAccess {
  const grant = grantsOf(grants);
  return async (session, signal, fresh) => {
    const g = await grant(session, signal, fresh);
    return { url: g.url.replace(/\/file$/, ''), authorization: `Files ${g.grant}` };
  };
}

function grantsOf(grants: FileGrantSource) {
  if (typeof grants !== 'function') throw new TypeError('fileGrantSource takes a function that asks for a grant');
  return keptGrants((session, signal) => grants({ session }, signal), isGrant, 'a file grant {grant, session, url, expires_at}');
}

function isGrant(value: unknown): value is FileGrant {
  const g = value as FileGrant | null;
  return (
    typeof g === 'object' &&
    g !== null &&
    typeof g.grant === 'string' &&
    g.grant !== '' &&
    typeof g.session === 'string' &&
    typeof g.url === 'string' &&
    /^https?:\/\//.test(g.url) &&
    typeof g.expires_at === 'string'
  );
}

/** What a refused transfer says: the problem's `code` and `detail`, else its status. */
function refusal(status: number, text: string): Error {
  let body: { code?: unknown; detail?: unknown } | null = null;
  try {
    body = JSON.parse(text) as { code?: unknown; detail?: unknown } | null;
  } catch {
    body = null;
  }
  const code = typeof body?.code === 'string' ? body.code : `http_${status}`;
  const detail = typeof body?.detail === 'string' ? body.detail : `the transfer answered ${status}`;
  return failure(code, detail);
}

function aborted(): DOMException {
  return new DOMException('The transfer was cancelled', 'AbortError');
}

/** A refused or broken send: what came back (status 0 for a connection that broke). */
interface Sent {
  readonly status: number;
  readonly text: string;
}

/** Sends `file` to `url` with `XMLHttpRequest`, which says how much of a body has gone (fetch
 * can't). */
function send(url: string, auth: string, file: Blob, progress: (sent: number, total: number) => void, signal: AbortSignal): Promise<Sent> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) {
      reject(aborted());
      return;
    }
    const xhr = new XMLHttpRequest();
    signal.addEventListener('abort', () => xhr.abort(), { once: true });
    xhr.open('POST', url);
    xhr.withCredentials = false;
    xhr.setRequestHeader('Authorization', auth);
    xhr.setRequestHeader('Content-Type', 'application/octet-stream');
    xhr.upload.onprogress = (e) => progress(e.loaded, e.lengthComputable ? e.total : file.size);
    xhr.onabort = () => reject(aborted());
    xhr.onerror = () => reject(failure('network', 'the connection broke'));
    xhr.onload = () => resolve({ status: xhr.status, text: xhr.responseText });
    xhr.send(file);
  });
}

/**
 * A `FileSource` that moves each file with Salsa itself, with a file grant from `grants`:
 * `<salsa-terminal>`'s `files`. It asks for a grant once per session and keeps it while it lives,
 * and asks again when it is near its end, or when Salsa answers 401 (an expired grant). An
 * upload's progress is what has gone; Salsa's refusal rejects with its `code` and its `detail` as
 * the message.
 */
export function fileGrantSource(grants: FileGrantSource): FileSource {
  const grant = grantsOf(grants);
  const at = (g: FileGrant, path: string) => `${g.url}?path=${encodeURIComponent(path)}`;
  return {
    async upload(request, signal) {
      const put = async (fresh: boolean) => {
        const g = await grant(request.session, signal, fresh);
        return send(at(g, request.path), `Files ${g.grant}`, request.file, request.progress, signal);
      };
      let sent = await put(false);
      // Once more with a new grant: the one kept had ended.
      if (sent.status === 401) sent = await put(true);
      if (sent.status < 200 || sent.status > 299) throw refusal(sent.status, sent.text);
      const answer = JSON.parse(sent.text) as { path?: unknown };
      return { path: typeof answer.path === 'string' ? answer.path : request.path };
    },
    async download(request, signal) {
      const get = async (fresh: boolean) => {
        const g = await grant(request.session, signal, fresh);
        const init: RequestInit = { headers: { Authorization: `Files ${g.grant}` }, credentials: 'omit', cache: 'no-store', signal };
        return fetch(at(g, request.path), init).catch((e: unknown) => {
          throw signal.aborted ? aborted() : failure('network', `the connection broke (${String(e)})`);
        });
      };
      let response = await get(false);
      if (response.status === 401) {
        void response.body?.cancel();
        response = await get(true);
      }
      if (!response.ok) throw refusal(response.status, await response.text());
      return response;
    },
  };
}
