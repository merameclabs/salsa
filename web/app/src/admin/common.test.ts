// The Connections page's rows read again: each row shown
// is taken whole from the list read again as far as the last row shown (readUntil), so a client that stops or starts changes its pill and a
// target changed elsewhere shows what it is now; one the read got past and no longer has was deleted
// elsewhere and says so; and no row moves, comes or goes.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type AdminTarget, type AdminTargetList, type ClientStatus, TargetSettingsSchema } from '@salsa/api';

import { consoleFields, readUntil, refreshed, withPort } from './common.ts';
import { build, initial, toDocument } from './schema-form.ts';

function target(name: string, client: ClientStatus | null, roles: string[] = []): AdminTarget {
  return {
    settings: { name, kind: 'vnc', address: { type: 'client' }, roles },
    client,
    source: 'api',
    etag: `"${name}"`,
  } as unknown as AdminTarget;
}

const on: ClientStatus = { hostname: 'pc', enrolled_at: '2026-12-10T00:00:00Z', connected: true, code_expires_at: null, key: null, waiting: false, version: null, build: null };
const off: ClientStatus = { ...on, connected: false };

const rows = (items: readonly (AdminTarget & { gone?: true })[]) => items.map((t) => [t.settings.name, t.client?.connected ?? null, t.gone === true]);

test('a row takes its client from the list read again, and the rest stay the same objects', () => {
  const shown = [target('a', on), target('b', on)];
  const merged = refreshed(shown, [target('a', on), target('b', off)], true);
  assert.deepEqual(rows(merged), [
    ['a', true, false],
    ['b', false, false],
  ]);
  assert.equal(merged[0], shown[0]);
});

test('a target changed elsewhere is shown as it is now, not its new client on its old settings', () => {
  const shown = [target('a', on)];
  const now = {
    settings: { name: 'a', kind: 'vnc', address: { type: 'tcp', host: '10.0.0.9', port: 5900 }, cert_sha256: null, roles: ['lab'] },
    client: null,
    source: 'api',
    etag: '"a2"',
  } as unknown as AdminTarget;
  const merged = refreshed(shown, [now], true);
  assert.equal(merged[0], now);
});

test('a row the read got past and no longer has was deleted: it says so, in its place', () => {
  const shown = [target('a', on), target('gone', on), target('z', on)];
  const merged = refreshed(shown, [target('a', on), target('z', on)], false);
  assert.deepEqual(rows(merged), [
    ['a', true, false],
    ['gone', true, true],
    ['z', true, false],
  ]);
});

test('with the whole list read, a missing last row was deleted too', () => {
  const merged = refreshed([target('a', on), target('last', on)], [target('a', on)], true);
  assert.deepEqual(rows(merged), [
    ['a', true, false],
    ['last', true, true],
  ]);
});

test('the last row of a page, deleted, is gone once the read has a later name, though it ends short of the list', () => {
  // Page 1 ended at c; c deleted, page 1 read again ends with d, never shown.
  const merged = refreshed([target('a', on), target('b', on), target('c', on)], [target('a', on), target('b', on), target('d', on)], false);
  assert.deepEqual(rows(merged), [
    ['a', true, false],
    ['b', true, false],
    ['c', true, true],
  ]);
});

test('rows a read short of them did not reach are kept as they were, and rows it newly has are not added', () => {
  const shown = [target('a', on), target('b', on), target('c', on)];
  // A read that stopped at a2, short of b (readUntil reads on past the last row shown).
  const merged = refreshed(shown, [target('a', off), target('a1', on), target('a2', on)], false);
  assert.deepEqual(rows(merged), [
    ['a', false, false],
    ['b', true, false],
    ['c', true, false],
  ]);
  assert.equal(merged[1], shown[1]);
});

test('a deleted row made again under its name is shown as it is now', () => {
  const merged = refreshed([{ ...target('a', on), gone: true }], [target('a', null)], true);
  assert.deepEqual(rows(merged), [['a', null, false]]);
});

test('with nothing changed, the list shown is kept as it is', () => {
  const shown = [target('a', on), target('n', null), { ...target('x', on), gone: true as const }];
  assert.equal(refreshed(shown, [target('a', { ...on }), target('n', null)], true), shown);
});

/** A server's list of `names`, `size` to a page, its cursor the last name of a page; each read counted. */
function server(names: string[], size: number, connected: (name: string) => boolean) {
  const reads: (string | undefined)[] = [];
  const page = async (cursor: string | undefined): Promise<AdminTargetList> => {
    reads.push(cursor);
    const after = [...names].sort().filter((name) => cursor === undefined || name > cursor);
    const items = after.slice(0, size).map((name) => target(name, connected(name) ? on : off));
    return { items, next_cursor: after.length > size ? (items.at(-1)?.settings.name ?? null) : null } as AdminTargetList;
  };
  return { page, reads };
}

test('rows pushed to a later page by targets added before them still follow their client', async () => {
  // Page 1 (two to a page) showed a and c, c connected; b1 and b2 were added, and c's client stopped.
  const shown = [target('a', on), target('c', on)];
  const { page, reads } = server(['a', 'b1', 'b2', 'c', 'd'], 2, (name) => name !== 'c');
  const fresh = await readUntil(page, 'c');
  assert.equal(reads.length, 2);
  assert.equal(fresh.complete, false);
  assert.deepEqual(rows(refreshed(shown, fresh.items, fresh.complete)), [
    ['a', true, false],
    ['c', false, false],
  ]);
});

test("reading until the last row shown stops there, and at the list's end", async () => {
  const many = server(['a', 'b', 'c', 'd', 'e', 'f'], 2, () => true);
  assert.equal((await readUntil(many.page, 'b')).items.length, 2);
  assert.equal(many.reads.length, 1);
  const short = server(['a', 'b', 'c'], 2, () => true);
  const all = await readUntil(short.page, 'z');
  assert.deepEqual([all.items.length, all.complete, short.reads.length], [3, true, 2]);
});

test("a list shown whole is read to its end, and one shown in part as far as it shows, with the cursor after it", async () => {
  // Folders: an act on one past the first page keeps the pages shown.
  const folders = ['f/a', 'f/b', 'f/c', 'f/d', 'f/e'];
  const reads: (string | undefined)[] = [];
  const page = async (cursor: string | undefined) => {
    reads.push(cursor);
    const after = folders.filter((path) => cursor === undefined || path > cursor);
    const items = after.slice(0, 2).map((path) => ({ path }));
    return { items, next_cursor: after.length > 2 ? (items.at(-1)?.path ?? null) : null };
  };
  const all = await readUntil(page, null, (item) => item.path);
  assert.deepEqual([all.items.map((item) => item.path), all.complete, all.next, reads.length], [folders, true, null, 3]);
  reads.length = 0;
  const part = await readUntil(page, 'f/c', (item) => item.path);
  assert.deepEqual([part.items.map((item) => item.path), part.complete, part.next, reads.length], [['f/a', 'f/b', 'f/c', 'f/d'], false, 'f/d', 2]);
  reads.length = 0;
  const first = await readUntil(page, '', (item) => item.path);
  assert.deepEqual([first.items.length, first.next, reads.length], [2, 'f/b', 1]);
});

test('the last row shown, deleted, with the list going on: the read stops past it, and it is gone', async () => {
  const shown = [target('a', on), target('b', on)];
  const { page } = server(['a', 'c', 'd'], 2, () => true);
  const fresh = await readUntil(page, 'b');
  assert.deepEqual(rows(refreshed(shown, fresh.items, fresh.complete)), [
    ['a', true, false],
    ['b', true, true],
  ]);
});

test('a Proxmox console’s terminal has no SSH account: the form fixes its fields as the server takes them', () => {
  const tree = build(TargetSettingsSchema as unknown as Record<string, unknown>);
  const defaults = initial(tree);
  // What a person typed before they chose Nothing stays in the form, but isn't sent.
  const typed = { ...defaults, '/kind': 'ssh', '/user': 'root', '/password_ref': 'pw', '/files': 'upload', '/max_sessions': '4' };
  assert.equal(consoleFields(typed, defaults), null);
  assert.equal(consoleFields({ ...typed, '/kind': 'vnc', '/host_trust/type': 'none' }, defaults), null);
  const console = { ...typed, '/host_trust/type': 'none' };
  const fixed = consoleFields(console, defaults);
  assert.notEqual(fixed, null);
  const doc = toDocument(tree, { ...console, ...fixed }) as Record<string, unknown>;
  assert.deepEqual(
    [doc['user'], doc['password_ref'], doc['max_sessions'], doc['sudo_path'], doc['files'], doc['host_trust']],
    [null, null, 10, '/usr/bin/sudo', 'off', { type: 'none' }],
  );
});

test('the port follows the kind until it is typed', () => {
  const port = (values: Record<string, string>, was?: string) => withPort(values, was)['/address/port'];
  assert.equal(port({ '/kind': 'ssh', '/address/port': '' }), '22');
  assert.equal(port({ '/kind': 'vnc', '/address/port': '22' }, 'ssh'), '5900');
  assert.equal(port({ '/kind': 'rdp', '/address/port': '5901' }, 'vnc'), '5901');
  // An address of another shape (a URL, a Salsa client) had none.
  assert.equal(port({ '/kind': 'rdp' }, 'vnc'), '3389');
});
