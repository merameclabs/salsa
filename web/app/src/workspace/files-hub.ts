// A session's files as the workspace shows them: the transfers of its `FileMoves` (@salsa/client),
// those an earlier page left half sent in the session it had, what the remote computer has to
// download, and what of them the person has put away. The Files panel and the cards over the screen
// (files.tsx) both draw it, and the session's menu and drops act through it.
//
// - **A reload** forgets the files being sent, and opens a new session: the old one waits for them a
//   while. The tab remembers the session of an unfinished upload (sessionStorage), and the page
//   after the reload lists it as `stranded`, to go on once the person has chosen the same file. An
//   address that was open there is closed: nothing sent from it would reach the new session.
// - **Leaving the page** with an upload going is asked about first.

import type { bestWay, FileMove, FileMoves, FilesAccess, FilesCopied, Picked } from '@salsa/client';

import { t } from '../messages/index.ts';
import { allows, clash, copiedText, endText, goneText, noticeText, type Offered, offeredOf, savedIn, slow, wayOf } from './files-model.ts';

/** A transfer, with the engine that moves it. */
export interface Row {
  readonly key: string;
  readonly move: FileMove;
  readonly moves: FileMoves;
}

/** What it takes of the session's client, which is in a chunk of its own (client.ts). */
export interface FilesClient {
  readonly FileMoves: new (session: string, access: FilesAccess) => FileMoves;
  readonly bestWay: typeof bestWay;
  readonly ownFiles: FilesAccess;
}

/** How long after its last file's download a folder's copy may still bring another. */
const COPY_MS = 30_000;

const ENDED: ReadonlySet<string> = new Set(['done', 'failed', 'cancelled']);

/** Whether a transfer is over, with nothing of it for the person to settle. */
export const settled = (move: FileMove): boolean => move.state === 'cancelled' || (move.state === 'done' && move.failed.length === 0);

const keyOf = (target: string): string => `salsa.files.${target}`;

export class FilesHub extends EventTarget {
  readonly target: string;
  readonly moves: FileMoves;
  readonly #client: FilesClient;
  /** The panel's folder on the target, where a drop goes: '' is the account's home. */
  folder = '';
  /** What was chosen for the desktop, while it may still go to a folder instead. */
  readonly #picked = new Map<number, Picked>();
  /** What a screen reader hears: how a transfer ended, what there is to download. */
  said = '';
  /** What the server said of the files that no transfer says. */
  onNotice: (text: string) => void = () => {};
  /** The names of the folders sent, which their rows are called by. */
  readonly folders = new Set<string>();
  /** The transfers and the offers the person, or time, has taken off the cards. */
  readonly #away = new Set<string>();
  /** The folders of the drive being downloaded: what is saved in them next comes too, while the copy
   * goes on. Each with its offers taken, and when one of them was last on its way. */
  readonly #taking = new Map<string, { readonly offers: Set<string>; at: number }>();
  /** The offers being downloaded, and those of the drive and the address that were: they aren't kept
   * to be taken twice, as a clipboard's copy is. */
  readonly #took = new Set<string>();
  readonly #states = new Map<string, string>();
  #old: FileMoves | null = null;
  #closed = false;
  #asks = false;
  #newest: string | null = null;
  readonly #unload = (e: BeforeUnloadEvent) => e.preventDefault();

  constructor(target: string, moves: FileMoves, client: FilesClient) {
    super();
    this.#client = client;
    this.target = target;
    this.moves = moves;
    moves.addEventListener('change', () => this.#changed());
    moves.addEventListener('copied', () => this.#copied());
    moves.addEventListener('ways', () => {
      this.#remember();
      this.#tell();
    });
    moves.addEventListener('notice', (e) => this.onNotice(noticeText(e.detail.name, e.detail.text)));
    void this.#recover();
  }

  /** The uploads the page before this one left in its session. */
  async #recover(): Promise<void> {
    const session = read(this.target);
    if (session === null || session === this.moves.session) return;
    const old = new this.#client.FileMoves(session, this.#client.ownFiles);
    await old.closeLink().catch(() => {});
    await old.recover().catch(() => 0);
    for (const { id, way } of old.list) if (way === 'link') old.cancel(id);
    const found = old.list.filter((m) => !ENDED.has(m.state)).length;
    if (found === 0 || this.#closed) {
      old.close();
      if (found === 0) this.#remember();
      return;
    }
    this.#old = old;
    old.addEventListener('change', () => this.#changed());
    this.#changed();
  }

  /** The transfers, oldest first. */
  get rows(): Row[] {
    return [this.#old, this.moves].flatMap((moves) => (moves === null ? [] : moves.list.flatMap((move) => this.#row(moves, move))));
  }

  #row(moves: FileMoves, move: FileMove): Row[] {
    const key = `${moves.session}:${move.id}`;
    if (!this.#closed || ENDED.has(move.state)) return [{ key, move: goneText(move, moves.copied), moves }];
    // With its session over, an upload has failed; a download is the browser's, which shows it.
    return move.direction === 'download' ? [] : [{ key, move: { ...move, state: 'failed', rate: null, left: null, error: { code: 'ended', message: '' } }, moves }];
  }

  /** What the remote computer has to download, newest first: what is on its way isn't among it. */
  get copied(): readonly Offered[] {
    return offeredOf(this.#left);
  }

  get #left(): readonly FilesCopied[] {
    return this.moves.copied.filter((c) => !this.#took.has(c.offer));
  }

  /** What the cards over the screen show. */
  get cards(): { readonly rows: Row[]; readonly copied: readonly Offered[] } {
    return { rows: this.rows.filter((r) => !this.#away.has(r.key)), copied: offeredOf(this.#left.filter((c) => !this.#away.has(c.offer))) };
  }

  /** Takes a transfer or an offer off the cards: the panel still has it. */
  putAway(...keys: readonly string[]): void {
    for (const key of keys) this.#away.add(key);
    this.#tell();
  }

  dismiss(row: Row): void {
    row.moves.dismiss(row.move.id);
  }

  /** Takes the transfers that are over off the list. */
  clear(): void {
    for (const row of this.rows) if (ENDED.has(row.move.state) && !clash(row.move)) this.dismiss(row);
  }

  /** Sends what a person chose or dropped. `into` is the folder it goes to, when it was chosen for
   * one; else the best way the target has, which for a folder is the one the panel shows. Whether
   * there was a way. */
  send(picked: Picked, into?: string): boolean {
    const { offered } = this.moves;
    const way = into === undefined ? (offered === null ? null : this.#client.bestWay(offered, 'upload')) : 'folder';
    if (way === null) return false;
    if (picked.files.length + picked.folders.length === 0) return true;
    for (const { name } of picked.files) if (name.includes('/')) this.folders.add(name.split('/')[0]!);
    if (way === 'link' && offered!.link === null) this.openLink();
    const { id } = this.moves.upload(picked, way === 'folder' ? { way, path: into ?? this.folder, ifExists: 'fail' } : { way });
    if (way !== 'folder') this.#picked.set(id, picked);
    return true;
  }

  /** Whether a transfer that will take long through the desktop could go to a folder instead. */
  faster({ move }: Row): boolean {
    return slow(move) && move.state === 'waiting' && this.#picked.has(move.id) && wayOf(this.moves.offered, 'folder', 'upload') !== null;
  }

  /** Sends it to the folder the panel shows. */
  toFolder({ move, moves }: Row): void {
    const picked = this.#picked.get(move.id)!;
    moves.cancel(move.id);
    moves.dismiss(move.id);
    this.send(picked, this.folder);
  }

  /** Whether files coming from the remote computer's clipboard keep others from going on it. */
  get busy(): boolean {
    const clipboard = wayOf(this.moves.offered, 'clipboard');
    return clipboard !== null && !clipboard.upload && this.moves.list.some((m) => m.direction === 'download' && m.way === 'clipboard' && !ENDED.has(m.state));
  }

  /** Makes the address the remote computer opens. */
  openLink(): void {
    this.moves.openLink().catch(() => this.onNotice(t('files.link.failed')));
  }

  /** Downloads files and folders of the target's folder `folder`, several as one ZIP. */
  download(paths: readonly string[], name: string): void {
    this.moves.download({ way: 'folder', paths, name });
  }

  /** Downloads what the remote computer has for the person. */
  take(copied: Offered): void {
    const folder = savedIn(copied);
    if (folder !== null) this.#taking.set(folder, { offers: new Set([...(this.#taking.get(folder)?.offers ?? []), ...copied.offers]), at: Date.now() });
    // (Before the downloads, which tell of themselves as they are made.)
    for (const offer of copied.offers) this.#took.add(offer);
    for (const offer of copied.offers) this.moves.download({ way: copied.way, offer, name: copied.names[0] ?? '' });
    this.putAway(...copied.offers);
  }

  /** The person doesn't want it. */
  decline(copied: Offered): void {
    this.putAway(...copied.offers);
    // (A clipboard's copy stays there, and in the panel; on the drive a program may wait.)
    if (copied.way !== 'clipboard') for (const offer of copied.offers) this.moves.decline(offer).catch(() => {});
  }

  /** Whether the target can move files in `direction`. */
  allows(direction: 'upload' | 'download'): boolean {
    return allows(this.moves.offered, direction);
  }

  /** Where a drop on the session goes: on its clipboard, in a folder, or by another way; null: nowhere now. */
  get dropsTo(): 'clipboard' | 'folder' | 'other' | null {
    const { offered } = this.moves;
    if (wayOf(offered, 'clipboard', 'upload') !== null) return 'clipboard';
    if (wayOf(offered, 'folder', 'upload') !== null) return 'folder';
    return offered !== null && this.#client.bestWay(offered, 'upload') !== null ? 'other' : null;
  }

  get closed(): boolean {
    return this.#closed;
  }

  /** The session is over: what it was sending is too. */
  close(): void {
    this.#closed = true;
    this.#old?.close();
    this.#ask(false);
    this.#tell();
  }

  #changed(): void {
    for (const { offer, direction, state, way } of this.moves.list) {
      if (offer === null || direction !== 'download') continue;
      if (!ENDED.has(state)) for (const taken of this.#taking.values()) if (taken.offers.has(offer)) taken.at = Date.now();
      if (state === 'failed' || state === 'cancelled' || (state === 'done' && way === 'clipboard')) this.#took.delete(offer);
      else this.#took.add(offer);
    }
    for (const { key, move } of this.rows) {
      const was = this.#states.get(key);
      if (was === move.state) continue;
      this.#states.set(key, move.state);
      if (was !== undefined && (ENDED.has(move.state) || (move.state === 'waiting' && move.direction === 'upload')) && move.state !== 'cancelled') this.said = endText(move, this.target);
      // (What a retry changes is news again.)
      if (!settled(move)) this.#away.delete(key);
    }
    this.#remember();
    this.#ask(this.moves.unfinished || this.#old?.unfinished === true);
    this.#tell();
  }

  /** What the page after a reload has to see to: an unfinished upload, an address that is open. */
  #remember(): void {
    const { moves } = this;
    const left = moves.unfinished || moves.offered?.link != null ? moves : this.#old !== null && this.#old.list.some((m) => !ENDED.has(m.state)) ? this.#old : null;
    keep(this.target, left?.session ?? null);
  }

  #copied(): void {
    this.#stopTaking();
    for (const each of this.cards.copied) if (this.#taking.has(savedIn(each) ?? '')) this.take(each);
    const newest = this.moves.copied.at(-1);
    if (newest !== undefined && newest.offer !== this.#newest && !this.#took.has(newest.offer)) this.said = copiedText(this.copied[0]!, this.target);
    this.#newest = newest?.offer ?? null;
    this.#tell();
  }

  /** Forgets the folders whose copy is over: nothing more comes from them without a click. */
  #stopTaking(): void {
    const going = new Set(this.moves.list.filter((m) => !ENDED.has(m.state)).map((m) => m.offer));
    for (const [folder, { offers, at }] of this.#taking) if (Date.now() - at > COPY_MS && ![...offers].some((o) => going.has(o))) this.#taking.delete(folder);
  }

  #ask(on: boolean): void {
    if (on === this.#asks) return;
    this.#asks = on;
    if (on) addEventListener('beforeunload', this.#unload);
    else removeEventListener('beforeunload', this.#unload);
  }

  #tell(): void {
    this.dispatchEvent(new Event('change'));
  }
}

function read(target: string): string | null {
  try {
    return sessionStorage.getItem(keyOf(target));
  } catch {
    return null;
  }
}

/** Remembers that `session` has an unfinished upload, for the page after a reload; null forgets. */
function keep(target: string, session: string | null): void {
  try {
    if (session === null) sessionStorage.removeItem(keyOf(target));
    else sessionStorage.setItem(keyOf(target), session);
  } catch {
    // No storage: a reload then finds nothing to go on with.
  }
}
