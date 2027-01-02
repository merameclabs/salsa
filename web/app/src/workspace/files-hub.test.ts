// What the workspace keeps of a session's files: where a drop goes, the cards a person puts away,
// what is said aloud, and the upload of a page since reloaded.

import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';

import type { FileMove, FileMoves, FilesCopied, FilesOffer, FileWay, Picked, UploadOptions } from '@salsa/client';
import { bestWay } from '@salsa/client';

import { type FilesClient, FilesHub } from './files-hub.ts';

const kept = new Map<string, string>();
Object.assign(globalThis, {
  sessionStorage: { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v), removeItem: (k: string) => kept.delete(k) },
});
let asks = 0;
Object.assign(globalThis, { addEventListener: () => asks++, removeEventListener: () => asks-- });
beforeEach(() => {
  kept.clear();
  asks = 0;
});

/** A `FileMoves` whose list the test sets. */
class Moves extends EventTarget {
  list: FileMove[] = [];
  copied: FilesCopied[] = [];
  offered: FilesOffer | null = null;
  unfinished = false;
  readonly sent: UploadOptions[] = [];
  /** The sessions with an upload to go on with. */
  static stranded = new Set<string>();
  readonly session: string;
  constructor(session: string) {
    super();
    this.session = session;
  }
  upload(_: Picked, options: UploadOptions): { id: number } {
    return { id: this.sent.push(options) };
  }
  cancel(id: number): void {
    this.dismiss(id);
  }
  readonly taken: (string | undefined)[] = [];
  download(options: { readonly offer?: string }): void {
    this.taken.push(options.offer);
  }
  readonly declined: string[] = [];
  decline(offer: string): Promise<void> {
    this.declined.push(offer);
    return Promise.resolve();
  }
  /** The sessions whose address was closed. */
  static shut: string[] = [];
  closeLink(): Promise<void> {
    Moves.shut.push(this.session);
    return Promise.resolve();
  }
  recover(): Promise<number> {
    if (!Moves.stranded.has(this.session)) return Promise.resolve(0);
    this.list = [move({ state: 'stranded' })];
    return Promise.resolve(1);
  }
  dismiss(id: number): void {
    this.set(this.list.filter((m) => m.id !== id));
  }
  close(): void {}
  set(list: FileMove[], unfinished = false): void {
    this.list = list;
    this.unfinished = unfinished;
    this.dispatchEvent(new Event('change'));
  }
  copy(copied: FilesCopied[]): void {
    this.copied = copied;
    this.dispatchEvent(new Event('copied'));
  }
}

const client = { FileMoves: Moves, bestWay, ownFiles: () => Promise.reject(new Error()) } as unknown as FilesClient;
const move = (change: Partial<FileMove> = {}): FileMove => ({
  id: 1, direction: 'upload', way: 'folder', name: 'a.txt', count: 1, path: null, state: 'going', done: 0, total: 1, rate: null, left: null, error: null, failed: [], offer: null, ...change,
});
const ways = (...names: FileWay[]): FilesOffer => ({ ways: names.map((way) => ({ way, upload: true, download: true, ready: true, why_not: null })), copied: [], max_bytes: null, link: null });
const made = (session = 's1') => {
  const moves = new Moves(session);
  return { moves, hub: new FilesHub('web-01', moves as unknown as FileMoves, client) };
};
const one: Picked = { files: [{ name: 'a.txt', file: new Blob(['a']) }], folders: [] };
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test('a drop goes to the clipboard, else to the folder the panel shows, and the panel’s own to its folder', () => {
  const { hub, moves } = made();
  assert.equal(hub.send(one), false);
  assert.equal(hub.dropsTo, null);
  moves.offered = ways('folder');
  hub.folder = '/srv';
  assert.equal(hub.dropsTo, 'folder');
  hub.send(one);
  moves.offered = ways('folder', 'clipboard');
  assert.equal(hub.dropsTo, 'clipboard');
  hub.send(one);
  hub.send(one, '/home');
  assert.deepEqual(moves.sent, [{ way: 'folder', path: '/srv', ifExists: 'fail' }, { way: 'clipboard' }, { way: 'folder', path: '/home', ifExists: 'fail' }]);
});

test('a card put away stays in the list, and comes back when the transfer goes again', () => {
  const { hub, moves } = made();
  moves.set([move({ state: 'done' })]);
  hub.putAway('s1:1');
  assert.equal(hub.cards.rows.length, 0);
  assert.equal(hub.rows.length, 1);
  moves.set([move({ state: 'queued' })]);
  assert.equal(hub.cards.rows.length, 1);
});

test('the ends of transfers and what was copied there are said, progress is not', () => {
  const { hub, moves } = made();
  moves.set([move()]);
  moves.set([move({ done: 1 })]);
  assert.equal(hub.said, '');
  moves.set([move({ state: 'done', path: '/srv/a.txt' })]);
  assert.equal(hub.said, 'a.txt: Sent to /srv/a.txt');
  moves.copy([{ offer: '9', way: 'clipboard', count: 2, names: ['b', 'c'], bytes: null }]);
  assert.equal(hub.said, '2 files copied on web-01');
});

test('clearing leaves what goes on, and what the person has yet to settle', () => {
  const { hub, moves } = made();
  moves.set([move(), move({ id: 2, state: 'done' }), move({ id: 3, state: 'failed', error: { code: 'exists', message: '' } }), move({ id: 4, state: 'failed', error: { code: 'failed', message: '' } })]);
  hub.clear();
  assert.deepEqual(hub.rows.map((r) => r.move.id), [1, 3]);
});

test('an unfinished upload asks before the page goes, and the page after it finds it', async () => {
  const { hub, moves } = made('before');
  moves.set([move()], true);
  assert.equal(asks, 1);
  assert.equal(kept.get('salsa.files.web-01'), 'before');
  hub.close();
  assert.equal(asks, 0);

  Moves.stranded = new Set(['before']);
  const after = made('after');
  await settle();
  assert.deepEqual(after.hub.rows.map((r) => [r.key, r.move.state]), [['before:1', 'stranded']]);
  assert.equal(kept.get('salsa.files.web-01'), 'before');

  Moves.stranded.clear();
  const none = made('later');
  await settle();
  assert.equal(none.hub.rows.length, 0);
  assert.equal(kept.size, 0);
});

test('an address left open by the page before a reload is closed, and what waited at it', async () => {
  const { moves } = made('with-address');
  moves.offered = { ...ways('link'), link: { expires_at: '2027-01-01T00:00:00Z', opened: null } };
  moves.dispatchEvent(new Event('ways'));
  assert.equal(kept.get('salsa.files.web-01'), 'with-address');
  Moves.shut = [];
  made('reloaded');
  await settle();
  assert.deepEqual([Moves.shut, kept.size], [['with-address'], 0]);
});

test('with its session over, an upload has failed and a download is the browser’s', () => {
  const { hub, moves } = made();
  moves.set([move(), move({ id: 2, direction: 'download' }), move({ id: 3, state: 'done' })]);
  hub.close();
  assert.deepEqual(hub.rows.map((r) => [r.move.id, r.move.state]), [[1, 'failed'], [3, 'done']]);
});

test('a folder on the drive once taken is taken to its end, and nothing else is', () => {
  const { hub, moves } = made();
  const saved = (offer: string, name: string): FilesCopied => ({ offer, way: 'drive', count: 1, names: [name], bytes: 10 });
  moves.copy([saved('1', 'trip/a.jpg'), saved('2', 'b.pdf')]);
  assert.deepEqual(moves.taken, []);
  hub.take(hub.cards.copied.find((c) => c.names[0] === 'trip/a.jpg')!);
  moves.copy([...moves.copied, saved('3', 'trip/day 1/c.jpg'), saved('4', 'other/d.jpg')]);
  assert.deepEqual(moves.taken, ['1', '3']);
  assert.deepEqual(hub.cards.copied.map((c) => c.offers), [['4'], ['2']]);
  hub.decline(hub.cards.copied[0]!);
  assert.deepEqual(moves.declined, ['4']);
  // What is sent from the session's address waits for the person: anyone may have opened it.
  moves.copy([{ offer: '5', way: 'link', count: 1, names: ['scan.pdf'], bytes: 10 }]);
  assert.deepEqual(moves.taken, ['1', '3']);
  assert.equal(hub.said, '1 file sent from web-01 · 10 bytes');
});

test('a folder taken from the drive is no longer once its copy is over', (t) => {
  t.mock.timers.enable({ apis: ['Date'] });
  const { hub, moves } = made();
  const saved = (offer: string): FilesCopied => ({ offer, way: 'drive', count: 1, names: [`Reports/${offer}.pdf`], bytes: 10 });
  const down = (id: number, state: FileMove['state']) => move({ id, direction: 'download', way: 'drive', offer: String(id), state });
  moves.copy([saved('1')]);
  hub.take(hub.copied[0]!);
  moves.set([down(1, 'going')]);
  // One that takes long keeps it; so does a short wait between two.
  t.mock.timers.tick(300_000);
  moves.copy([...moves.copied, saved('2')]);
  moves.set([down(1, 'done'), down(2, 'done')]);
  t.mock.timers.tick(20_000);
  moves.copy([...moves.copied, saved('3')]);
  moves.set([down(1, 'done'), down(2, 'done'), down(3, 'done')]);
  assert.deepEqual(moves.taken, ['1', '2', '3']);
  t.mock.timers.tick(30_001);
  moves.copy([...moves.copied, saved('4')]);
  assert.deepEqual(moves.taken, ['1', '2', '3']);
  assert.deepEqual(hub.cards.copied.map((c) => c.offers), [['4']]);
});

test('what is being downloaded, or was, is not offered again; what failed and a clipboard’s copy are', () => {
  const { hub, moves } = made();
  const saved = (offer: string, name: string): FilesCopied => ({ offer, way: 'drive', count: 1, names: [name], bytes: 9e6 });
  const down = (id: number, offer: string, change: Partial<FileMove> = {}) => move({ id, direction: 'download', way: 'drive', offer, ...change });
  const offered = () => hub.copied.map((c) => c.offers);
  moves.copy([saved('1', 'two/p0.bin')]);
  hub.take(hub.copied[0]!);
  assert.deepEqual(offered(), []);
  moves.set([down(1, '1')]);
  moves.copy([...moves.copied, saved('2', 'two/p1.bin')]);
  assert.deepEqual([moves.taken, offered()], [['1', '2'], []]);
  moves.set([down(1, '1', { state: 'done' }), down(2, '2', { state: 'cancelled' })]);
  assert.deepEqual(offered(), [['2']]);
  // Its row cleared, it stays had.
  moves.set([]);
  assert.deepEqual(offered(), [['2']]);

  moves.copy([{ offer: '9', way: 'clipboard', count: 1, names: ['a'], bytes: 1 }]);
  moves.set([down(3, '9', { way: 'clipboard' })]);
  assert.deepEqual(offered(), []);
  moves.set([down(3, '9', { way: 'clipboard', state: 'done' })]);
  assert.deepEqual(offered(), [['9']]);
});

test('large files waiting for a desktop may go to a folder instead, where it has one', () => {
  const { hub, moves } = made();
  moves.offered = ways('clipboard');
  hub.send(one);
  moves.set([move({ way: 'clipboard', state: 'waiting', total: 2e9 })]);
  assert.equal(hub.faster(hub.rows[0]!), false);
  moves.offered = ways('clipboard', 'folder');
  assert.equal(hub.faster(hub.rows[0]!), true);
  hub.toFolder(hub.rows[0]!);
  assert.deepEqual([moves.list, moves.sent.at(-1)], [[], { way: 'folder', path: '', ifExists: 'fail' }]);
});

test('a download whose files are no longer on the clipboard says to copy them again', () => {
  const { hub, moves } = made();
  const failed = move({ direction: 'download', way: 'clipboard', offer: '7', state: 'failed', error: { code: 'target_unavailable', message: '' } });
  moves.copied = [{ offer: '7', way: 'clipboard', count: 1, names: ['a'], bytes: 1 }];
  moves.set([failed]);
  assert.equal(hub.rows[0]!.move.error?.code, 'target_unavailable');
  moves.copy([]);
  assert.equal(hub.rows[0]!.move.error?.code, 'source_gone');
});
