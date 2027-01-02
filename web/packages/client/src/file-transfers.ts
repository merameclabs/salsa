// A session's file transfers, with no UI: what Salsa's app and `<salsa-terminal>` and
// `<salsa-desktop>` move files with, over the session's transfers in Salsa's API
// (`/live-sessions/{id}/files`, `/folder`, `/transfers`).
//
// - **An upload** goes as parts of `File.slice()`, each a request of its own, in order: no file is
//   read whole, and a broken connection costs the parts that were on their way. After a break the
//   engine asks how far the server has got and goes on from there.
// - **How far** is the server's to say: each file has an `offset` it has got to and an `until` it
//   takes bytes up to. In the folder way that is the file's end.
// - **The pace** (`Pace`) is about a second of the link's own speed on its way at once, in up to
//   `LANES` requests: a fast link stays full across its round trips, and on a slow one a part is
//   small, so that the session's keys pass between two of them. A file's next part starts once the
//   one before it has left the page: the server reads them in order, and parts sent side by side
//   share one HTTP/2 connection, where the one that waits can hold up the one it waits for.
// - **An offer** (the clipboard, drive and link ways) sends nothing until the remote computer reads
//   it: `until` moves as it reads, and `offset` with it when it reads somewhere else. It may read
//   it again once it has it whole (a second paste): the transfer then goes on from `done`, also
//   one the person has taken off the list.
// - **A download** is the browser's own: the engine asks for one and opens its address, so the
//   bytes never pass through the page, and its progress is what the server says.
// - **The list** is every transfer of the page in this session, newest last, each an immutable
//   `FileMove` replaced at each change; `change` is dispatched when it changes, at most every
//   `TELL_MS` for progress alone.

import { failure } from './grants.ts';

/** How files move to and from a target: its folders, the remote clipboard, the Salsa drive of an
 * RDP session, or a one-time link opened on the remote computer. */
export type FileWay = 'folder' | 'clipboard' | 'drive' | 'link';

/** One way a session's files can move, as `GET files` says it. */
export interface FileWayOffer {
  readonly way: FileWay;
  readonly upload: boolean;
  readonly download: boolean;
  /** Whether it can be used now. */
  readonly ready: boolean;
  /** Why it can't: a code, else null. */
  readonly why_not?: string | null;
}

/** Files the remote computer has for the person: copied there, or saved on the Salsa drive. */
export interface FilesCopied {
  readonly offer: string;
  readonly way: FileWay;
  readonly count: number;
  /** The first few names. */
  readonly names: readonly string[];
  /** Their size in all, when the remote computer said it. */
  readonly bytes: number | null;
}

/** What a session can do with files. */
export interface FilesOffer {
  readonly ways: readonly FileWayOffer[];
  readonly copied: readonly FilesCopied[];
  /** The largest file the server takes, or null: any. */
  readonly max_bytes: number | null;
  /** The session's address that is good now (the link way), and who opened it; null: none. */
  readonly link: { readonly expires_at: string; readonly opened: { readonly at: string; readonly address: string; readonly by: 'browser' | 'command' } | null } | null;
}

/** An address for the remote computer to open, which takes the session's files and gives its own. */
export interface SessionLink {
  readonly url: string;
  /** When it closes if nobody has opened it. */
  readonly expires_at: string;
  /** `self_signed`: the remote's browser warns of it, and shows `certificate_sha256`. */
  readonly certificate: 'trusted' | 'self_signed';
  readonly certificate_sha256: string | null;
}

export interface FolderEntry {
  readonly name: string;
  readonly kind: 'file' | 'folder' | 'other';
  readonly size: number | null;
  /** RFC 3339, when the target says it. */
  readonly modified_at: string | null;
  /** False for a name that isn't text: it only comes down inside its folder. */
  readonly usable: boolean;
}

/** A folder of the target, whole: folders first, then by name. */
export interface FolderListing {
  /** Its absolute path, `/` between its parts. */
  readonly path: string;
  /** The folder it is in, or null at the top. */
  readonly parent: string | null;
  readonly entries: readonly FolderEntry[];
  /** It has more than were read (`MOST_ENTRIES`). */
  readonly more: boolean;
}

/** A file to send, with the name it goes by: its path in the folder dropped or chosen with it. */
export interface PickedFile {
  readonly file: Blob;
  /** `/` between its parts: `photos/2026/a.jpg`. */
  readonly name: string;
}

/** What a person chose or dropped: its files, and the folders that hold none. */
export interface Picked {
  readonly files: readonly PickedFile[];
  readonly folders: readonly string[];
}

/**
 * Where a transfer is:
 * - `queued`: behind the others of this page;
 * - `waiting`: for the remote computer to read it (an offer), or for the browser to begin a download;
 * - `going`, `retrying` (the connection broke: it goes on by itself), `paused`;
 * - `stranded`: an upload of a page since reloaded, which needs its files chosen again (`give`);
 * - ended: `done`, `failed`, `cancelled`.
 */
export type FileMoveState = 'queued' | 'waiting' | 'going' | 'retrying' | 'paused' | 'stranded' | 'done' | 'failed' | 'cancelled';

/** A transfer, as the page shows it. */
export interface FileMove {
  /** The page's own number for it, from 1. */
  readonly id: number;
  readonly direction: 'upload' | 'download';
  readonly way: FileWay;
  /** The file's name, or the folder's; the first file's of several. */
  readonly name: string;
  /** How many files it has. */
  readonly count: number;
  /** The remote computer's offer a download is of; else null. */
  readonly offer: string | null;
  /** An upload's folder on the target, or where its one file is once done; else null. */
  readonly path: string | null;
  readonly state: FileMoveState;
  /** The bytes moved, and in all (null: not known). */
  readonly done: number;
  readonly total: number | null;
  /** Bytes a second of late, or null before it is known. */
  readonly rate: number | null;
  /** Seconds left at that rate, or null. */
  readonly left: number | null;
  /** Why it failed (`code`), with the server's words; else null. */
  readonly error: { readonly code: string; readonly message: string } | null;
  /** The files of it that failed while the rest went on. */
  readonly failed: readonly { readonly name: string; readonly code: string; readonly message: string }[];
}

/** What to do about a file that is there already. */
export type IfExists = 'replace' | 'keep_both' | 'fail';

export interface UploadOptions {
  /** `folder` by default. */
  readonly way?: FileWay;
  /** The folder way's folder on the target; empty or absent is the account's home. */
  readonly path?: string;
  /** `fail` by default. */
  readonly ifExists?: IfExists;
}

export interface DownloadOptions {
  readonly way?: FileWay;
  /** The folder way's files and folders; several come as one ZIP. */
  readonly paths?: readonly string[];
  /** The clipboard way's: `FilesCopied.offer`. */
  readonly offer?: string;
  /** What the row calls it until the server has named it. */
  readonly name?: string;
}

/** Where a session's files are in Salsa's API, and what a request there carries. `fresh` asks for
 * a new grant: the last was refused. */
export type FilesAccess = (session: string, signal: AbortSignal, fresh: boolean) => Promise<{ readonly url: string; readonly authorization: string | null }>;

/** What the server tells a session's page of its files, over the session. */
export type FilesNotice =
  | ({ readonly type: 'copied' } & FilesCopied)
  | { readonly type: 'gone'; readonly offer: string }
  | { readonly type: 'wanted'; readonly transfer: string; readonly file: number; readonly offset: number; readonly until: number }
  | { readonly type: 'changed'; readonly transfer: string; readonly state: string; readonly bytes: number; readonly size: number | null }
  /** What the session can do with files has changed. */
  | { readonly type: 'ways' }
  /** The remote computer was refused something, or it waits: of the file `name`, if about one. */
  | { readonly type: 'notice'; readonly name: string | null; readonly text: string };

interface RemoteError {
  readonly code: string;
  readonly detail: string;
}

interface RemoteFile {
  readonly index: number;
  readonly name: string;
  readonly path?: string | null;
  readonly size?: number | null;
  readonly offset: number;
  readonly until: number;
  readonly state: string;
  readonly error?: RemoteError | null;
}

/** The transfer as the API answers it. */
interface Remote {
  readonly id: string;
  readonly direction: 'upload' | 'download';
  readonly way: FileWay;
  readonly name: string;
  readonly path?: string | null;
  readonly state: string;
  readonly size?: number | null;
  readonly bytes: number;
  readonly count?: number;
  readonly files?: readonly RemoteFile[];
  readonly part_bytes: number;
  readonly url?: string | null;
  readonly error?: RemoteError | null;
}

/** The most requests sending parts at once, in a session: under a browser's 6 to one server. */
const LANES = 4;
/** The most transfers going at once: the server's own limit. */
const GOING = 4;
/** A part's least and first size. */
const LEAST_PART = 256 * 1024;
const FIRST_PART = 1024 * 1024;
/** The most files of one transfer: a larger folder goes as several, one after the other. */
const MOST_FILES = 10_000;
/** The most entries of a folder read. */
const MOST_ENTRIES = 10_000;
/** Progress alone is told this often. */
const TELL_MS = 200;
/** What a rate is measured over. */
const RATE_MS = 4000;
/** How often the server is asked about what only it knows, while nothing came over the session. */
const ASK_MS = 1000;
/** The longest wait before another try. */
const MOST_WAIT_MS = 15_000;

/** The speed of late, from how far something had got at each moment. */
export class Rate {
  #seen: { at: number; done: number }[] = [];

  /** `done` bytes in all had moved at `at` (ms). */
  saw(at: number, done: number): void {
    const last = this.#seen.at(-1);
    // Gone back (a retry): what was measured no longer holds.
    if (last !== undefined && done < last.done) this.#seen = [];
    this.#seen.push({ at, done });
    while (this.#seen.length > 2 && this.#seen[1]!.at < at - RATE_MS) this.#seen.shift();
  }

  /** Bytes a second, or null before half a second of it. */
  get value(): number | null {
    const [first, last] = [this.#seen[0], this.#seen.at(-1)];
    if (first === undefined || last === undefined || last.at - first.at < 500) return null;
    return ((last.done - first.done) * 1000) / (last.at - first.at);
  }

  forget(): void {
    this.#seen = [];
  }
}

/** How large the next part is, and whether it may go now. */
export class Pace {
  readonly #rate = new Rate();
  #acked = 0;
  #out = 0;
  #lanes = 0;
  #idle = 0;

  /** The next part's size, of a transfer whose parts are at most `most`. */
  size(most: number): number {
    const rate = this.#rate.value;
    const want = rate === null ? FIRST_PART : Math.max(LEAST_PART, Math.floor(rate / 4));
    return Math.min(want, most);
  }

  /** Whether another part may go beside what is on its way. */
  room(): boolean {
    if (this.#lanes === 0) return true;
    const rate = this.#rate.value;
    return this.#lanes < LANES && this.#out < (rate ?? FIRST_PART);
  }

  sent(bytes: number): void {
    const now = performance.now();
    if (this.#lanes === 0) {
      // Nothing was sent for a while: that time says nothing of the link.
      if (now - this.#idle > 1000) this.#rate.forget();
      this.#rate.saw(now, this.#acked);
    }
    this.#lanes++;
    this.#out += bytes;
  }

  /** A part of `bytes` ended; whether the server took it. */
  ended(bytes: number, taken: boolean): void {
    this.#lanes--;
    this.#out -= bytes;
    this.#idle = performance.now();
    if (!taken) return;
    this.#acked += bytes;
    this.#rate.saw(this.#idle, this.#acked);
  }
}

/** A failed request: the API's `code` and words, and its status (0: nothing came back). */
type Refused = Error & { readonly code: string; readonly status: number };

function refused(status: number, text: string): Refused {
  let body: { code?: unknown; detail?: unknown } | null = null;
  try {
    body = JSON.parse(text) as { code?: unknown; detail?: unknown } | null;
  } catch {
    // Not the API's: a proxy's page.
  }
  const code = typeof body?.code === 'string' ? body.code : status === 0 ? 'network' : `http_${status}`;
  const words = typeof body?.detail === 'string' ? body.detail : status === 0 ? 'the connection broke' : `the server answered ${status}`;
  return Object.assign(failure(code, words), { status }) as Refused;
}

/** Whether the same request may do better in a while: the connection, a server starting again, a
 * proxy that lost it, or no room yet. */
function passing(e: unknown): boolean {
  const status = (e as Partial<Refused>).status;
  return status === 0 || status === 429 || status === 502 || status === 503 || status === 504;
}

const aborted = (e: unknown): boolean => e instanceof DOMException && e.name === 'AbortError';

/** Waits `ms`, or until the browser is back on a network; rejects when `signal` aborts. */
function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const end = () => {
      clearTimeout(timer);
      globalThis.removeEventListener?.('online', go);
      signal.removeEventListener('abort', stop);
    };
    const go = () => {
      end();
      resolve();
    };
    const stop = () => {
      end();
      reject(new DOMException('', 'AbortError'));
    };
    const timer = setTimeout(go, ms);
    globalThis.addEventListener?.('online', go);
    signal.addEventListener('abort', stop);
    if (signal.aborted) stop();
  });
}

/** The wait before try `n` (from 0), a little different each time. */
const waitOf = (n: number): number => Math.min(MOST_WAIT_MS, 500 * 2 ** n) * (0.75 + Math.random() / 2);

/** A file of an upload under way. */
interface Sending {
  readonly index: number;
  readonly name: string;
  readonly file: Blob;
  /** The server has it up to here, and takes it up to `until`. */
  offset: number;
  until: number;
  /** Sent, or on its way, up to here. */
  next: number;
  /** How much of each part on its way has gone, by where the part starts. */
  readonly out: Map<number, { readonly abort: AbortController; readonly size: number; gone: number }>;
}

/** An upload's files that go as one transfer. */
interface Batch {
  readonly files: readonly PickedFile[];
  readonly folders: readonly string[];
}

/** A transfer under way. */
class Move {
  view: FileMove;
  remote: string | null = null;
  partBytes = 8 * 1024 * 1024;
  /** The files it still sends, by their number there. */
  readonly sending = new Map<number, Sending>();
  batches: Batch[] = [];
  /** All its files. */
  files: readonly PickedFile[] = [];
  folders: readonly string[] = [];
  options: UploadOptions = {};
  /** The bytes of the batches done before this one. */
  before = 0;
  /** The names of what went. */
  readonly went = new Set<string>();
  /** The bytes of this batch's files that are whole. */
  base = 0;
  readonly rate = new Rate();
  /** Ends what is under way: a pause's, a cancel's. */
  abort = new AbortController();
  /** When the server last said something of it. */
  heard = 0;
  /** Wakes the sender: a part ended, the server wants more. */
  wake: () => void = () => {};
  /** Starts it, or goes on with it. */
  run: () => Promise<void> = () => Promise.resolve();
  started = false;
  /** Off the list, but the remote computer may still read it. */
  hidden = false;
  /** How often the server wanted something of it: what was asked before the last is old. */
  reads = 0;
  /** Its download has been opened. */
  opened = false;
  /** Its files, for a page that comes after this one (`stranded`). */
  wants: readonly RemoteFile[] = [];

  constructor(view: FileMove) {
    this.view = view;
  }

  get over(): boolean {
    return ended(this.view.state);
  }
}

/** Whether a transfer in `state` has ended. */
export function ended(state: FileMoveState): boolean {
  return state === 'done' || state === 'failed' || state === 'cancelled';
}

/** The way a person's files go best, of those `offer` has now: pasted where they want them on a
 * desktop that takes that, else into a folder, else through the Salsa drive or a link. */
export function bestWay(offer: FilesOffer, direction: 'upload' | 'download'): FileWay | null {
  const ready = (way: FileWay) => offer.ways.some((w) => w.way === way && w.ready && w[direction]);
  return (['clipboard', 'folder', 'drive', 'link'] as const).find(ready) ?? null;
}

/** `FileMoves` events. */
export interface FileMovesEventMap {
  /** The list changed. */
  change: Event;
  /** What the remote computer has for the person changed. */
  copied: Event;
  /** What the session can do with files was read: `offered`. */
  ways: Event;
  /** The remote computer was refused something, or it waits: of the file `name`, if about one. */
  notice: CustomEvent<{ readonly name: string | null; readonly text: string }>;
}

/** The files of one session: what it can do, the target's folders, and the page's transfers. */
export class FileMoves extends EventTarget {
  /** The session whose files these are. */
  readonly session: string;
  readonly #access: FilesAccess;
  readonly #moves: Move[] = [];
  readonly #pace = new Pace();
  readonly #gone = new AbortController();
  #list: readonly FileMove[] = [];
  #offer: FilesOffer | null = null;
  #copied: readonly FilesCopied[] = [];
  #next = 1;
  #told = 0;
  #link: SessionLink | null = null;
  /** The server tells this page of its transfers: it is seldom asked. */
  #pushed = false;
  #telling: ReturnType<typeof setTimeout> | null = null;
  #asking: ReturnType<typeof setInterval> | null = null;
  /** How many transfers the server is being asked for, and what it said meanwhile of ones this page
   * doesn't know: it may tell of a transfer before it has answered with its id. */
  #making = 0;
  #early: FilesNotice[] = [];

  constructor(session: string, access: FilesAccess) {
    super();
    this.session = session;
    this.#access = access;
  }

  declare addEventListener: <K extends keyof FileMovesEventMap>(type: K, listener: (event: FileMovesEventMap[K]) => void, options?: AddEventListenerOptions | boolean) => void;
  declare removeEventListener: <K extends keyof FileMovesEventMap>(type: K, listener: (event: FileMovesEventMap[K]) => void, options?: EventListenerOptions | boolean) => void;

  /** The page's transfers in this session, oldest first. */
  get list(): readonly FileMove[] {
    return this.#list;
  }

  /** What the remote computer has for the person, newest last. */
  get copied(): readonly FilesCopied[] {
    return this.#copied;
  }

  /** What the session can do with files, as `offer()` last said; null before. */
  get offered(): FilesOffer | null {
    return this.#offer;
  }

  /** Whether leaving the page would lose something: an upload that hasn't ended. */
  get unfinished(): boolean {
    return this.#moves.some((m) => m.view.direction === 'upload' && ['queued', 'going', 'retrying', 'paused'].includes(m.view.state));
  }

  // -- What the session can do -------------------------------------------------------------------

  /** Which ways the session's files can move now. */
  async offer(signal?: AbortSignal): Promise<FilesOffer> {
    const got = (await this.#json('GET', '/files', undefined, signal)) as {
      ways: FileWayOffer[];
      copied?: { offer: string; way: FileWay; files: { name: string; kind?: string; size?: number | null }[]; left_out?: number }[];
      max_bytes?: number | null;
      link?: FilesOffer['link'];
    };
    // (Newest last, as they come over the session.)
    this.#copied = (got.copied ?? []).toReversed().map((c) => ({
      offer: c.offer,
      way: c.way,
      // (Folders alone count as themselves.)
      count: c.files.filter((f) => f.kind !== 'folder').length + (c.left_out ?? 0) || c.files.length,
      names: c.files.slice(0, 3).map((f) => f.name),
      bytes: (c.left_out ?? 0) > 0 || c.files.some((f) => f.kind !== 'folder' && f.size == null) ? null : c.files.reduce((sum, f) => sum + (f.size ?? 0), 0),
    }));
    this.#offer = { ways: got.ways, copied: this.#copied, max_bytes: got.max_bytes ?? null, link: got.link ?? null };
    if (this.#offer.link === null) this.#link = null;
    this.dispatchEvent(new Event('copied'));
    this.dispatchEvent(new Event('ways'));
    return this.#offer;
  }

  /** The folder `path` of the target, or the account's home. */
  async folder(path = '', signal?: AbortSignal): Promise<FolderListing> {
    const entries: FolderEntry[] = [];
    let after: string | null = null;
    for (;;) {
      const query = new URLSearchParams();
      if (path !== '') query.set('path', path);
      if (after !== null) query.set('after', after);
      const page = (await this.#json('GET', `/folder?${query}`, undefined, signal)) as {
        path: string;
        parent?: string | null;
        entries: (Omit<FolderEntry, 'size' | 'modified_at'> & Partial<FolderEntry>)[];
        next?: string | null;
      };
      for (const e of page.entries) entries.push({ name: e.name, kind: e.kind, size: e.size ?? null, modified_at: e.modified_at ?? null, usable: e.usable !== false });
      after = page.next ?? null;
      if (after === null || entries.length >= MOST_ENTRIES) return { path: page.path, parent: page.parent ?? null, entries, more: after !== null };
    }
  }

  /** Makes the folder `path`, and those it is in. */
  async makeFolder(path: string): Promise<string> {
    return ((await this.#json('POST', '/folder', { path })) as { path: string }).path;
  }

  // -- Transfers ---------------------------------------------------------------------------------

  /** Sends what a person chose or dropped. */
  upload(picked: Picked, options: UploadOptions = {}): FileMove {
    const { files, folders } = picked;
    if (files.length + folders.length === 0) throw new TypeError('upload() needs a file');
    const tops = new Set([...files.map((f) => f.name), ...folders].map((n) => n.split('/')[0]!));
    const first = files[0]?.name ?? folders[0]!;
    const move = this.#add({
      direction: 'upload',
      way: options.way ?? 'folder',
      // One folder dropped is called by its name.
      name: tops.size === 1 ? first.split('/')[0]! : first,
      count: files.length,
      path: options.path ?? null,
      total: bytesOf(files),
    });
    move.options = options;
    move.files = files;
    move.folders = folders;
    move.batches = batchesOf(files, folders);
    move.run = () => this.#upload(move);
    this.#start();
    return move.view;
  }

  /** Sends what was dropped, the best way the target has (`bestWay`), beside what is there already:
   * null when nothing was, or the target takes none. To be called in the `drop` event itself. */
  async drop(data: DataTransfer): Promise<FileMove | null> {
    const dropped = droppedFiles(data);
    const way = bestWay(await this.offer(), 'upload');
    const picked = await dropped;
    if (way === null || picked.files.length + picked.folders.length === 0) return null;
    return this.upload(picked, { way, ifExists: 'keep_both' });
  }

  /** Asks for files of the target, and has the browser save them. */
  download(options: DownloadOptions): FileMove {
    const { paths, offer, way = 'folder' } = options;
    const move = this.#add({
      direction: 'download',
      way,
      name: options.name ?? paths?.[0]?.split('/').findLast((p) => p !== '') ?? '',
      count: paths?.length ?? 1,
      offer: offer ?? null,
      path: null,
      total: null,
    });
    move.run = async () => {
      const body = { direction: 'download', way, ...(paths === undefined ? {} : { paths }), ...(offer === undefined ? {} : { offer }) };
      await this.#request(move, body, (made) => this.#heard(move, made));
    };
    this.#start();
    return move.view;
  }

  /** Stops sending an upload until `resume`. */
  pause(id: number): void {
    const move = this.#of(id);
    if (move === undefined || move.view.direction !== 'upload' || !['going', 'retrying', 'queued'].includes(move.view.state)) return;
    this.#set(move, { state: 'paused', rate: null, left: null });
    move.abort.abort();
  }

  /** Goes on with a paused upload, or tries again what failed: the whole transfer, or the files of
   * it that did. `ifExists` is what the person chose for those that were there already. */
  resume(id: number, ifExists?: IfExists): void {
    const move = this.#of(id);
    if (move === undefined) return;
    const { state, failed, direction } = move.view;
    if (state !== 'paused' && state !== 'failed' && (state !== 'done' || failed.length === 0)) return;
    move.abort = new AbortController();
    move.started = false;
    move.rate.forget();
    if (ifExists !== undefined) move.options = { ...move.options, ifExists };
    if (state !== 'paused') {
      // The server has done with that one: another takes what didn't go, and only that (the remote
      // computer pastes all of an offer, or nothing).
      move.remote = null;
      move.opened = false;
      if (direction === 'upload') {
        const left = (name: string) => offers(move) || !move.went.has(name);
        const files = move.files.filter((f) => left(f.name));
        const first = files[0]?.name ?? '/';
        move.batches = batchesOf(files, move.folders.filter(left));
        move.before = 0;
        this.#set(move, { total: bytesOf(files), ...(move.went.size > 0 ? { count: files.length, ...(first.includes('/') ? {} : { name: first }) } : {}) });
      }
      this.#set(move, { done: 0 });
    }
    this.#set(move, { state: 'queued', error: null, failed: [] });
    this.#start();
  }

  /** Ends a transfer: what has been sent of a file that isn't whole is removed there. */
  cancel(id: number): void {
    const move = this.#of(id);
    if (move === undefined || move.over) return;
    this.#finish(move, { state: 'cancelled' });
    if (move.remote !== null) void this.#end(move.remote);
  }

  /** Takes an ended transfer off the list. */
  dismiss(id: number): void {
    const at = this.#moves.findIndex((m) => m.view.id === id && m.over);
    if (at < 0) return;
    const move = this.#moves[at]!;
    if (stands(move)) move.hidden = true;
    else this.#moves.splice(at, 1);
    this.#tell(true);
  }

  /**
   * The uploads an earlier page left half sent in this session: each is on the list as `stranded`,
   * until `give` has its files again. How many there are.
   */
  async recover(): Promise<number> {
    const { items } = (await this.#json('GET', '/transfers')) as { items: Remote[] };
    let found = 0;
    for (const { id, direction, state } of items) {
      if (direction !== 'upload' || !LIVE.has(state) || this.#moves.some((m) => m.remote === id)) continue;
      const remote = (await this.#json('GET', `/transfers/${id}`)) as Remote;
      const move = this.#add({ direction, way: remote.way, name: remote.name, count: remote.files?.length ?? 1, path: remote.path ?? null, total: remote.size ?? null });
      move.remote = id;
      move.partBytes = remote.part_bytes;
      move.wants = remote.files ?? [];
      this.#set(move, { state: 'stranded', done: remote.bytes });
      found++;
    }
    return found;
  }

  /** Goes on with a `stranded` upload, with its files chosen again: whether they are the same
   * (every file it still needs, by its name and size). */
  give(id: number, picked: Picked): boolean {
    const move = this.#of(id);
    if (move?.view.state !== 'stranded') return false;
    const left = move.wants.filter((f) => LIVE.has(f.state));
    const found = left.map((want) => picked.files.find((f) => f.file.size === want.size && (f.name === want.name || (left.length === 1 && baseOf(f.name) === baseOf(want.name)))));
    if (found.some((f) => f === undefined)) return false;
    move.files = left.map((f, i) => ({ name: f.name, file: found[i]!.file }));
    move.batches = [{ files: move.files, folders: [] }];
    move.base = Math.max(0, (move.view.total ?? 0) - bytesOf(move.files));
    for (const [i, f] of left.entries()) move.sending.set(f.index, sendingOf(f, found[i]!.file));
    move.run = () => this.#upload(move);
    this.#set(move, { state: 'queued' });
    this.#start();
    return true;
  }

  /** What the server said over the session. */
  notice(n: FilesNotice): void {
    if (this.#making > 0 && (n.type === 'wanted' || n.type === 'changed') && !this.#moves.some((m) => m.remote === n.transfer)) {
      this.#early.push(n);
      return;
    }
    switch (n.type) {
      case 'copied': {
        const { type: _, ...copied } = n;
        // The clipboard holds one copy at a time; the drive's files add up.
        this.#copied = [...this.#copied.filter((c) => c.offer !== n.offer && (n.way !== 'clipboard' || c.way !== n.way)), copied];
        this.dispatchEvent(new Event('copied'));
        return;
      }
      case 'gone':
        this.#copied = this.#copied.filter((c) => c.offer !== n.offer);
        this.dispatchEvent(new Event('copied'));
        return;
      case 'ways':
        void this.offer().catch(() => {});
        return;
      case 'notice':
        this.dispatchEvent(new CustomEvent('notice', { detail: { name: n.name, text: n.text } }));
        return;
      case 'wanted': {
        const move = this.#moves.find((m) => m.remote === n.transfer);
        const file = move?.sending.get(n.file);
        // Another page's, gone with its files: the remote computer is told now, not in a while.
        if (move === undefined) void this.#end(n.transfer);
        else if (file !== undefined) {
          move.reads++;
          if (stands(move)) this.#reread(move);
          this.#wanted(move, file, n.offset, n.until);
        }
        return;
      }
      case 'changed': {
        this.#pushed = true;
        const move = this.#moves.find((m) => m.remote === n.transfer);
        // (One made elsewhere, by a script of the person's or before a reload, is not this page's.)
        if (move !== undefined && !move.over) {
          move.heard = performance.now();
          if (!LIVE.has(n.state) || (move.view.direction === 'download' && !move.opened)) void this.#ask(move);
          else if (!sends(move)) this.#progress(move, n.state, n.bytes, n.size);
        }
      }
    }
  }

  /** Says the person doesn't want what the remote computer has for them: a program there that waits
   * for it to be taken goes on. */
  async decline(offer: string): Promise<void> {
    await this.#json('POST', `/files/${encodeURIComponent(offer)}/dismiss`);
  }

  /** Makes the session's address, to open on the remote computer (the link way): the one before it
   * is closed. It is told once; `offer()` says whether it was opened. */
  async openLink(): Promise<SessionLink> {
    this.#link = (await this.#json('POST', '/link')) as SessionLink;
    await this.offer().catch(() => {});
    return this.#link;
  }

  /** Closes the session's address. */
  async closeLink(): Promise<void> {
    await this.#json('POST', '/link/close');
    await this.offer().catch(() => {});
  }

  /** The address this page made, while it is good; null before, and once it is closed. */
  get link(): SessionLink | null {
    return this.#link;
  }

  /** The session is back after a break: what it said meanwhile is asked. */
  refresh(): void {
    for (const move of this.#moves) if (!move.over && move.remote !== null) void this.#ask(move);
  }

  /** Ends the engine: nothing is sent or told any more. What the browser is saving goes on. */
  close(): void {
    this.#gone.abort();
    for (const move of this.#moves) move.abort.abort();
    if (this.#telling !== null) clearTimeout(this.#telling);
    if (this.#asking !== null) clearInterval(this.#asking);
  }

  // -- The list ----------------------------------------------------------------------------------

  #of(id: number): Move | undefined {
    return this.#moves.find((m) => m.view.id === id);
  }

  #add(view: Pick<FileMove, 'direction' | 'way' | 'name' | 'count' | 'path' | 'total'> & Partial<FileMove>): Move {
    const move = new Move({ offer: null, ...view, id: this.#next++, state: 'queued', done: 0, rate: null, left: null, error: null, failed: [] });
    this.#moves.push(move);
    this.#tell(true);
    return move;
  }

  #set(move: Move, change: Partial<FileMove>): void {
    const state = change.state ?? move.view.state;
    const now = state !== move.view.state || change.error !== undefined || change.failed !== undefined;
    move.view = { ...move.view, ...change };
    this.#tell(now);
  }

  #tell(now: boolean): void {
    if (this.#gone.signal.aborted) return;
    const due = this.#told + TELL_MS - performance.now();
    if (!now && due > 0) {
      this.#telling ??= setTimeout(() => this.#tell(true), due);
      return;
    }
    if (this.#telling !== null) clearTimeout(this.#telling);
    this.#telling = null;
    this.#told = performance.now();
    this.#list = this.#moves.filter((m) => !m.hidden).map((m) => m.view);
    this.dispatchEvent(new Event('change'));
  }

  /** `move` ended as `change` says: the next one starts. */
  #finish(move: Move, change: Partial<FileMove>): void {
    if (move.over) return;
    this.#set(move, { rate: null, left: null, ...change });
    move.abort.abort();
    this.#start();
  }

  #fail(move: Move, e: unknown): void {
    const { code = 'internal', message = String(e) } = e as Partial<Refused>;
    // (There it would wait for the rest, and come back after a reload.)
    if (!move.over && move.remote !== null && code !== 'ended') void this.#end(move.remote);
    this.#finish(move, { state: 'failed', error: { code, message } });
  }

  /** Starts what is queued, while there is room. */
  #start(): void {
    for (const move of this.#moves) {
      if (this.#moves.filter((m) => m.view.state === 'going' || m.view.state === 'retrying').length >= GOING) return;
      if (move.view.state !== 'queued' || move.started) continue;
      move.started = true;
      // (An offer waits once the server has it.)
      if (move.view.direction === 'download') this.#set(move, { state: 'waiting' });
      else if (sends(move)) this.#set(move, { state: 'going' });
      this.#run(move);
    }
    this.#asking ??= setInterval(() => this.#askAll(), ASK_MS);
  }

  #run(move: Move): void {
    move.run().catch((e: unknown) => {
      if (!aborted(e) && !this.#gone.signal.aborted) this.#fail(move, e);
    });
  }

  /** The remote computer reads an offer again that it had whole. */
  #reread(move: Move): void {
    move.abort = new AbortController();
    move.hidden = false;
    move.rate.forget();
    this.#set(move, { state: 'going', done: 0, error: null, failed: [] });
    this.#run(move);
    this.#asking ??= setInterval(() => this.#askAll(), ASK_MS);
  }

  /** How far `move` is, with its rate. */
  #progress(move: Move, state: string, bytes: number, size: number | null | undefined): void {
    const done = move.before + bytes;
    move.rate.saw(performance.now(), done);
    const total = move.view.direction === 'upload' ? move.view.total : (size ?? move.view.total);
    const rate = move.rate.value;
    const shown: FileMoveState = move.view.state === 'retrying' || move.view.state === 'paused' ? move.view.state : state === 'waiting' ? 'waiting' : state === 'paused' ? 'paused' : 'going';
    this.#set(move, { state: shown, done, total, rate, left: rate === null || rate <= 0 || total === null ? null : Math.max(0, total - done) / rate });
  }

  // -- What the server says ----------------------------------------------------------------------

  #askAll(): void {
    const live = this.#moves.filter((m) => !m.over && m.view.state !== 'queued');
    if (live.length === 0) {
      if (this.#asking !== null) clearInterval(this.#asking);
      this.#asking = null;
      return;
    }
    const since = performance.now() - ASK_MS * (this.#pushed ? 10 : 1.5);
    for (const move of live) {
      if (move.remote !== null && !sends(move) && move.view.state !== 'stranded' && move.heard < since) void this.#ask(move);
    }
  }

  /** The server's transfer `id`. */
  async #remote(id: string, signal?: AbortSignal): Promise<Remote> {
    try {
      return (await this.#json('GET', `/transfers/${id}`, undefined, signal)) as Remote;
    } catch (e) {
      // It goes with its session, and no file of it is meant.
      throw (e as Partial<Refused>).status === 404 ? Object.assign(failure('ended', (e as Error).message), { status: 404 }) : e;
    }
  }

  /** Reads how `move` is. */
  async #ask(move: Move): Promise<void> {
    move.heard = performance.now();
    const { remote: id, reads } = move;
    try {
      const remote = await this.#remote(id!);
      // (Read again since it was asked: an end it says is the last reading's.)
      if (move.reads !== reads && !LIVE.has(remote.state)) void this.#ask(move);
      else if (move.remote === id) this.#heard(move, remote);
    } catch (e) {
      if (!passing(e) && move.remote === id) this.#fail(move, e);
    }
  }

  #heard(move: Move, remote: Remote): void {
    if (move.over) return;
    move.remote = remote.id;
    move.partBytes = remote.part_bytes;
    move.heard = performance.now();
    const files = remote.files ?? [];
    if (move.view.direction === 'download') {
      if (remote.name !== '' && remote.name !== move.view.name) this.#set(move, { name: remote.name });
      if (remote.url != null && !move.opened && LIVE.has(remote.state)) {
        move.opened = true;
        openDownload(remote.url);
      }
    } else {
      for (const f of files) {
        const file = move.sending.get(f.index);
        if (file === undefined) continue;
        if (!LIVE.has(f.state)) this.#fileOver(move, file);
        else this.#wanted(move, file, f.offset, f.until);
      }
    }
    if (LIVE.has(remote.state)) {
      if (!sends(move)) this.#progress(move, remote.state, remote.bytes, remote.size);
      return;
    }
    const failed = files.flatMap((f) => (f.error == null ? [] : [{ name: f.name, code: f.error.code, message: f.error.detail }]));
    const last = move.batches.length <= 1;
    const all = [...move.view.failed, ...failed];
    for (const f of files) if (f.state === 'done') move.went.add(f.name);
    // (A transfer some of whose files failed is `failed`, the others where they went.)
    if (remote.state === 'done' || (remote.state === 'failed' && files.length > 0 && files.every((f) => f.state === 'done' || f.error != null))) {
      if (!last) {
        // The next of a large folder's transfers.
        move.before += bytesOf(move.batches[0]!.files);
        move.batches.shift();
        move.remote = null;
        move.sending.clear();
        this.#set(move, { failed: all });
        move.wake();
        return;
      }
      const error = failed[0];
      if (move.went.size === 0 && error !== undefined) {
        this.#finish(move, { state: 'failed', failed: all, error: { code: error.code, message: error.message } });
        return;
      }
      const path = files.length === 1 ? (files[0]!.path ?? move.view.path) : (remote.path ?? move.view.path);
      const done = remote.state === 'done' && move.view.total !== null && move.view.direction === 'upload' ? move.view.total : move.before + remote.bytes;
      this.#finish(move, { state: 'done', failed: all, done, total: remote.size ?? move.view.total, path });
    } else if (remote.state === 'cancelled') this.#finish(move, { state: 'cancelled' });
    else {
      const why = remote.error ?? files.find((f) => f.error != null)?.error ?? null;
      this.#finish(move, { state: 'failed', error: { code: why?.code ?? 'internal', message: why?.detail ?? '' } });
    }
  }

  // -- Sending -----------------------------------------------------------------------------------

  async #upload(move: Move): Promise<void> {
    const { signal } = move.abort;
    // After a pause: how far the server has got.
    if (move.remote !== null) await this.#sync(move);
    while (!move.over) {
      if (move.remote === null) await this.#make(move);
      let tries = 0;
      let broke: { readonly why: unknown; readonly file: Sending } | null = null;
      const id = move.remote;
      while (!move.over && move.remote === id) {
        signal.throwIfAborted();
        const woken = new Promise<void>((resolve) => {
          move.wake = resolve;
        });
        for (const part of this.#parts(move)) {
          void this.#part(move, part.file, part.from, part.to).then(
            () => {
              tries = 0;
              move.wake();
            },
            (e: unknown) => {
              // (One that is there already is that file's alone: the others go on.)
              if ((e as Partial<Refused>).code === 'exists') this.#fileOver(move, part.file);
              else if (!aborted(e)) broke = { why: e, file: part.file };
              move.wake();
            },
          );
        }
        await Promise.race([woken, pause(ASK_MS, signal)]);
        if (move.over) return;
        const lost = broke as { readonly why: Refused; readonly file: Sending } | null;
        broke = null;
        if (lost === null) {
          // Every file is in: the server says how the whole ended.
          if (move.sending.size === 0) await this.#sync(move);
          continue;
        }
        const { why, file: of } = lost;
        // A part was lost: the rest on their way are dropped, and the server says where it is.
        for (const file of move.sending.values()) drop(file);
        if (!passing(why) && why.status !== 409) {
          // Refused: this file's own end, or the whole's, as the server has it.
          await this.#sync(move);
          if (!move.over && move.sending.has(of.index)) throw why;
          continue;
        }
        if (why.status === 409 && tries > 5) throw why;
        if (why.status === 0) await this.#readable(move);
        if (why.status !== 409) {
          this.#set(move, { state: 'retrying', rate: null, left: null });
          move.rate.forget();
        }
        if (why.status !== 409 || tries > 0) await pause(waitOf(tries), signal);
        tries++;
        await this.#sync(move);
      }
    }
  }

  /** Makes the server's transfer of `move`'s next batch. */
  async #make(move: Move): Promise<void> {
    const [batch] = move.batches;
    const { files, folders } = batch!;
    const { way = 'folder', path, ifExists = 'fail' } = move.options;
    const body = {
      direction: 'upload',
      way,
      // (What is there already is the folder's alone to say.)
      ...(way !== 'folder' ? {} : { if_exists: ifExists, ...(path === undefined || path === '' ? {} : { path }) }),
      files: [
        ...files.map(({ file, name }) => ({ name, size: file.size, ...(file instanceof File && file.lastModified > 0 ? { modified_at: secondsOf(file.lastModified) } : {}) })),
        ...folders.map((name) => ({ name, size: 0, kind: 'folder' })),
      ],
    };
    await this.#request(move, body, (made) => {
      move.base = 0;
      move.sending.clear();
      for (const f of made.files ?? []) if (f.index < files.length) move.sending.set(f.index, sendingOf(f, files[f.index]!.file));
      this.#heard(move, made);
    });
  }

  /** Asks the server for the transfer `body` says, which `then` has as it was made. */
  async #request(move: Move, body: unknown, then: (made: Remote) => void): Promise<void> {
    this.#making++;
    try {
      const made = (await this.#again(move, () => this.#json('POST', '/transfers', body, move.abort.signal))) as Remote;
      if (move.over) void this.#end(made.id);
      else then(made);
    } finally {
      this.#making--;
      for (const n of this.#early.splice(0)) this.notice(n);
    }
  }

  /** Does `call` until the server answers it, while what stops it passes. */
  async #again<T>(move: Move, call: () => Promise<T>): Promise<T> {
    const back = move.view.state;
    for (let tries = 0; ; tries++) {
      try {
        const answer = await call();
        if (move.view.state === 'retrying') this.#set(move, { state: back === 'retrying' ? 'going' : back });
        return answer;
      } catch (e) {
        if (!passing(e) || move.over) throw e;
        this.#set(move, { state: 'retrying', rate: null, left: null });
        await pause(waitOf(tries), move.abort.signal);
      }
    }
  }

  /** Asks how far the server has got with `move`, and goes on from there. */
  async #sync(move: Move): Promise<void> {
    const remote = await this.#again(move, () => this.#remote(move.remote!, move.abort.signal));
    for (const f of remote.files ?? []) {
      const file = move.sending.get(f.index);
      if (file === undefined) continue;
      drop(file);
      file.offset = f.offset;
      file.next = f.offset;
      file.until = f.until;
    }
    this.#heard(move, remote);
  }

  /** The parts to send now: each file's next, those of the first files first. */
  *#parts(move: Move): Generator<{ file: Sending; from: number; to: number }> {
    for (const file of move.sending.values()) {
      while ([...file.out.values()].every((out) => out.gone === out.size) && (file.next < file.until || (file.file.size === 0 && move.view.way === 'folder' && !file.out.has(0)))) {
        const to = Math.min(file.next + this.#pace.size(move.partBytes), file.until);
        if (!this.#pace.room()) return;
        const from = file.next;
        file.next = to;
        yield { file, from, to };
      }
    }
  }

  async #part(move: Move, file: Sending, from: number, to: number): Promise<void> {
    const abort = new AbortController();
    const out = { abort, size: to - from, gone: 0 };
    file.out.set(from, out);
    this.#pace.sent(to - from);
    let taken = false;
    try {
      const signal = AbortSignal.any([abort.signal, move.abort.signal]);
      const progress = (gone: number) => {
        out.gone = Math.min(gone, to - from);
        if (out.gone === out.size) move.wake();
        this.#sent(move);
      };
      const answer = (await this.#put(`/transfers/${move.remote}/files/${file.index}?offset=${from}`, file.file.slice(from, to), progress, signal)) as { offset: number; until: number; state: string };
      taken = true;
      if (file.out.get(from) === out) file.out.delete(from);
      if (move.view.state === 'retrying') this.#set(move, { state: 'going' });
      if (answer.state === 'done') move.went.add(file.name);
      if (!LIVE.has(answer.state)) this.#fileOver(move, file);
      // (Answers may come out of order: the furthest holds.)
      else if (answer.offset >= file.offset) this.#wanted(move, file, answer.offset, answer.until);
      this.#sent(move);
    } finally {
      if (file.out.get(from) === out) file.out.delete(from);
      this.#pace.ended(to - from, taken);
    }
  }

  /** The server wants `file` from `offset` up to `until`. */
  #wanted(move: Move, file: Sending, offset: number, until: number): void {
    // Somewhere else than where it is being sent: what is on its way is of no use there.
    if (offset < file.offset || offset > file.next) {
      drop(file);
      file.next = offset;
    }
    file.offset = offset;
    file.until = until;
    move.wake();
  }

  #fileOver(move: Move, file: Sending): void {
    if (offers(move)) {
      // It may be read again.
      file.offset = file.until = file.file.size;
      drop(file);
      return;
    }
    if (!move.sending.delete(file.index)) return;
    drop(file);
    move.base += file.file.size;
    move.wake();
  }

  /** An upload's progress: what the server has, and what has gone of the parts on their way. */
  #sent(move: Move): void {
    if (move.over || move.view.way !== 'folder') return;
    let bytes = move.base;
    for (const f of move.sending.values()) {
      bytes += f.offset;
      for (const out of f.out.values()) bytes += out.gone;
    }
    this.#progress(move, 'going', Math.min(bytes, (move.view.total ?? bytes) - move.before), null);
  }

  /** Whether the page can still read what it sends: a file moved or changed on this computer since
   * it was chosen breaks a request as the network does. */
  async #readable(move: Move): Promise<void> {
    for (const { file, offset } of move.sending.values()) {
      if (file.size === 0) continue;
      const at = Math.min(offset, file.size - 1);
      await file
        .slice(at, at + 1)
        .arrayBuffer()
        .catch(() => {
          throw failure('changed_here', 'the file was changed or moved on this computer');
        });
      return;
    }
  }

  // -- Requests ----------------------------------------------------------------------------------

  async #end(id: string): Promise<void> {
    await this.#json('POST', `/transfers/${id}/cancel`).catch(() => {});
  }

  /** One request, again with a new grant if the one it had was refused. */
  async #with<T>(signal: AbortSignal, send: (url: string, authorization: string | null) => Promise<T>): Promise<T> {
    const first = await this.#access(this.session, signal, false);
    try {
      return await send(first.url, first.authorization);
    } catch (e) {
      if ((e as Partial<Refused>).status !== 401 || first.authorization === null) throw e;
      const next = await this.#access(this.session, signal, true);
      return send(next.url, next.authorization);
    }
  }

  #json(method: string, path: string, body?: unknown, signal: AbortSignal = this.#gone.signal): Promise<unknown> {
    return this.#with(signal, async (url, authorization) => {
      const init: RequestInit = {
        method,
        signal,
        cache: 'no-store',
        credentials: authorization === null ? 'same-origin' : 'omit',
        headers: {
          Accept: 'application/json, application/problem+json',
          ...(authorization === null ? {} : { Authorization: authorization }),
          ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      };
      const response = await fetch(url + path, init).catch((e: unknown) => {
        throw aborted(e) ? e : refused(0, '');
      });
      const text = await response.text().catch(() => '');
      if (!response.ok) throw refused(response.status, text);
      return text === '' ? undefined : (JSON.parse(text) as unknown);
    });
  }

  /** Sends a part, with `XMLHttpRequest`, which says how much of it has gone. */
  #put(path: string, part: Blob, progress: (gone: number) => void, signal: AbortSignal): Promise<unknown> {
    return this.#with(signal, (url, authorization) => sendPart('POST', url + path, authorization, part, progress, signal));
  }
}

/** Sends `body` with `XMLHttpRequest`: its JSON answer, or a refusal. */
function sendPart(method: string, url: string, authorization: string | null, body: Blob, progress: (gone: number) => void, signal: AbortSignal): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const stop = () => reject(new DOMException('', 'AbortError'));
    if (signal.aborted) {
      stop();
      return;
    }
    const xhr = new XMLHttpRequest();
    const abort = () => xhr.abort();
    signal.addEventListener('abort', abort, { once: true });
    xhr.onloadend = () => signal.removeEventListener('abort', abort);
    xhr.open(method, url);
    if (authorization !== null) xhr.setRequestHeader('Authorization', authorization);
    xhr.setRequestHeader('Content-Type', 'application/octet-stream');
    xhr.upload.onprogress = (e) => progress(e.loaded);
    xhr.onabort = stop;
    xhr.onerror = () => reject(refused(0, ''));
    xhr.onload = () => {
      if (xhr.status < 200 || xhr.status > 299) reject(refused(xhr.status, xhr.responseText));
      else resolve(JSON.parse(xhr.responseText) as unknown);
    };
    xhr.send(body);
  });
}

/** The server's states of a transfer, and of a file, that isn't over. */
const LIVE: ReadonlySet<string> = new Set(['waiting', 'going', 'paused']);

/** Whether the page sends `move` at its own pace: a folder upload, whose sender hears how far it is
 * with each part. */
const sends = (move: Move): boolean => move.view.direction === 'upload' && move.view.way === 'folder';

/** Whether `move` is an offer that is over and can still be read: pasted again, or from the Salsa
 * drive what the clipboard couldn't have. */
const stands = (move: Move): boolean => offers(move) && (move.view.state === 'done' || move.view.state === 'failed');

/** Whether `move` is an offer, which the remote computer reads as it likes. */
const offers = (move: Move): boolean => move.view.direction === 'upload' && move.view.way !== 'folder';

const bytesOf = (files: readonly PickedFile[]): number => files.reduce((sum, f) => sum + f.file.size, 0);

const baseOf = (name: string): string => name.split('/').at(-1)!;

function sendingOf(f: RemoteFile, file: Blob): Sending {
  return { index: f.index, name: f.name, file, offset: f.offset, until: f.until, next: f.offset, out: new Map() };
}

/** An upload's files and folders as the server takes them: so many at a time. */
function batchesOf(files: readonly PickedFile[], folders: readonly string[]): Batch[] {
  const out: Batch[] = [];
  for (let i = 0; i < files.length || i === 0; i += MOST_FILES) out.push({ files: files.slice(i, i + MOST_FILES), folders: i === 0 ? folders : [] });
  return out;
}

/** Gives up the parts of `file` on their way. */
function drop(file: Sending): void {
  const out = [...file.out.values()];
  file.out.clear();
  for (const { abort } of out) abort.abort();
  file.next = file.offset;
}

/** A time as the server takes it: whole seconds, in UTC. */
const secondsOf = (ms: number): string => `${new Date(ms).toISOString().slice(0, 19)}Z`;

/** Has the browser save what `url` answers. On the page's own origin that is a link's `download`;
 * on another, which takes no such link, a frame nobody sees, so that an answer that isn't a file
 * doesn't take the page's place. */
function openDownload(url: string): void {
  const at = new URL(url, location.href);
  if (at.origin === location.origin) {
    const a = document.createElement('a');
    a.href = at.href;
    a.download = '';
    a.hidden = true;
    document.body.append(a);
    a.click();
    a.remove();
    return;
  }
  const frame = document.createElement('iframe');
  frame.hidden = true;
  frame.src = at.href;
  document.body.append(frame);
  // The browser has the download by then; the frame is of no more use.
  setTimeout(() => frame.remove(), 60_000);
}

// -- What a person chose or dropped ----------------------------------------------------------------

/** The name a file goes by on the target: as one code point a character (a Mac splits `ü`). */
const named = (name: string): string => name.normalize('NFC');

/** The files of a file picker's list, or a folder picker's with their paths in it. */
export function pickedFiles(list: Iterable<File>): Picked {
  return { files: Array.from(list, (file) => ({ file, name: named(file.webkitRelativePath || file.name) })), folders: [] };
}

/** The files and folders of a drop, its folders read to their ends. To be called in the `drop`
 * event itself: what was dropped is gone after it. */
export function droppedFiles(data: DataTransfer): Promise<Picked> {
  const files: PickedFile[] = [];
  const folders: string[] = [];
  const walk = async (entry: FileSystemEntry, at: string): Promise<void> => {
    const name = at + named(entry.name);
    if (entry.isFile) {
      files.push({ file: await new Promise<File>((resolve, reject) => (entry as FileSystemFileEntry).file(resolve, reject)), name });
      return;
    }
    const reader = (entry as FileSystemDirectoryEntry).createReader();
    let empty = true;
    for (;;) {
      const some = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject));
      if (some.length === 0) break;
      empty = false;
      for (const each of some) await walk(each, `${name}/`);
    }
    if (empty) folders.push(name);
  };
  const tops = Array.from(data.items)
    .filter((item) => item.kind === 'file')
    .map((item) => [item.webkitGetAsEntry?.() ?? null, item.getAsFile()] as const);
  return (async () => {
    for (const [entry, file] of tops) {
      if (entry !== null) await walk(entry, '');
      else if (file !== null) files.push({ file, name: named(file.name) });
    }
    return { files, folders };
  })();
}
