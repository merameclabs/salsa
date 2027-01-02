// The Files panel's words: sizes and times as a person reads them, what each state of a transfer
// says, why it failed, which ways a target has, and a path in its parts.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { FileMove, FilesOffer, FileWayOffer } from '@salsa/client';

import { allows, clash, copiedText, crumbs, errorText, inside, leftText, nameText, noticeText, offeredOf, sizeText, stateText, wayOf, whyNone } from './files-model.ts';

const move = (change: Partial<FileMove> = {}): FileMove => ({
  id: 1,
  direction: 'upload',
  way: 'folder',
  name: 'report.pdf',
  count: 1,
  path: null,
  state: 'going',
  done: 0,
  total: null,
  rate: null,
  left: null,
  error: null,
  offer: null,
  failed: [],
  ...change,
});
const way = (change: Partial<FileWayOffer> = {}): FileWayOffer => ({ way: 'folder', upload: true, download: true, ready: true, why_not: null, ...change });
const offer = (...ways: FileWayOffer[]): FilesOffer => ({ ways, copied: [], max_bytes: null, link: null });

test('a size is in the unit a person would say it in', () => {
  const sizes: [number, string][] = [
    [0, '0 bytes'],
    [1, '1 byte'],
    [999, '999 bytes'],
    [1000, '1 kB'],
    [48_213, '48 kB'],
    [999_499, '999 kB'],
    [999_950, '1 MB'],
    [4_249_000, '4.2 MB'],
    [2_100_000_000, '2.1 GB'],
    [12_300_000_000_000, '12 TB'],
    [5_000_000_000_000_000, '5000 TB'],
  ];
  for (const [bytes, text] of sizes) assert.equal(sizeText(bytes), text);
});

test('the time left is rough, and never nothing', () => {
  assert.equal(leftText(0.2), '5 seconds left');
  assert.equal(leftText(41), '45 seconds left');
  assert.equal(leftText(58), '1 min left');
  assert.equal(leftText(3599), '1 h 0 min left');
  assert.equal(leftText(9000), '2 h 30 min left');
});

test('a transfer is called by its file, its folder, or its first file', () => {
  assert.equal(nameText(move()), 'report.pdf');
  assert.equal(nameText(move({ count: 3 })), 'report.pdf and 2 more');
  assert.equal(nameText(move({ name: 'photos', count: 212 }), true), 'photos (212 files)');
});

test('several files downloaded are one ZIP, with no count', () => {
  assert.equal(nameText(move({ direction: 'download', name: 'remote.zip', count: 2 })), 'remote.zip');
});

test('each state of a transfer says what goes on and what to do', () => {
  assert.equal(stateText(move({ done: 1.2e9, total: 4e9, rate: 45e6, left: 62 }), 'web-01'), '1.2 GB of 4 GB · 45 MB/s · 1 min left');
  assert.equal(stateText(move({ done: 300 }), 'web-01'), '300 bytes');
  assert.match(stateText(move({ state: 'waiting', way: 'clipboard' }), 'fin-01'), /Click a folder on fin-01 and press Ctrl\+V/);
  assert.match(stateText(move({ state: 'waiting', way: 'link' }), 'kiosk'), /Ready to download on kiosk/);
  assert.match(stateText(move({ state: 'stranded', done: 8e6 }), 'web-01'), /Choose the same file to go on from 8 MB/);
  assert.equal(stateText(move({ state: 'done', path: '/home/alice/report.pdf' }), 'web-01'), 'Sent to /home/alice/report.pdf');
  assert.equal(stateText(move({ state: 'done', direction: 'download' }), 'web-01'), 'Saved in your downloads');
  assert.equal(
    stateText(move({ state: 'done', count: 3, failed: [{ name: 'a.txt', code: 'permission_denied', message: 'x' }] }), 'web-01'),
    'a.txt didn’t go: You may not save files in that folder. Choose another one. The others did.',
  );
});

test('a failure says what a person can do, else the server’s own words', () => {
  assert.equal(errorText({ code: 'permission_denied', message: 'no' }, 'download'), 'You may not read this file.');
  assert.equal(errorText({ code: 'name_refused', message: "a name can't end in a dot" }, 'upload'), "A name can't end in a dot.");
  assert.equal(errorText({ code: 'name_refused', message: 'Is this so?' }, 'upload'), 'Is this so?');
  assert.equal(errorText({ code: 'a_new_one', message: '' }, 'upload'), 'It didn’t work. Try again.');
});

test('a computer that can’t be reached says why in its own words', () => {
  const why = 'this computer’s screen is locked: unlock it first, then move files';
  assert.equal(errorText({ code: 'target_unavailable', message: why }, 'download'), `The other computer’s files can’t be reached now: ${why}.`);
  assert.equal(errorText({ code: 'target_unavailable', message: '' }, 'download'), 'The other computer’s files can’t be reached now. Try again in a moment.');
});

test('what the server says of a file begins with its name', () => {
  assert.equal(noticeText('small.zip', 'it left the drive before it was downloaded'), 'small.zip: It left the drive before it was downloaded.');
  assert.equal(noticeText(null, 'Files are being downloaded'), 'Files are being downloaded.');
});

test('files that were there already are named, and whether the others went', () => {
  const at = (...names: string[]) => names.map((name) => ({ name, code: 'exists', message: '' }));
  const error = { code: 'exists', message: '' };
  assert.equal(stateText(move({ state: 'done', count: 3, failed: at('c2.txt') }), 'web-01'), 'c2.txt is already there. The others were sent.');
  assert.equal(stateText(move({ state: 'done', count: 9, failed: at('a', 'b', 'c', 'd') }), 'web-01'), '4 files are already there: a, b, c…. The others were sent.');
  assert.equal(stateText(move({ state: 'failed', count: 2, error, failed: at('a', 'b') }), 'web-01'), '2 files are already there: a, b.');
  assert.equal(stateText(move({ state: 'failed', error, failed: at('a') }), 'web-01'), 'A file with this name is already there.');
});

test('only files that are there already ask whether to replace them', () => {
  const exists = { name: 'a', code: 'exists', message: '' };
  assert.equal(clash(move({ state: 'failed', error: { code: 'exists', message: '' } })), true);
  assert.equal(clash(move({ state: 'failed', error: { code: 'failed', message: '' } })), false);
  assert.equal(clash(move({ state: 'done', failed: [exists] })), true);
  assert.equal(clash(move({ state: 'done', failed: [exists, { ...exists, code: 'permission_denied' }] })), false);
  assert.equal(clash(move({ state: 'done' })), false);
});

test('the ways that can be used, and why none can', () => {
  const ready = way();
  assert.equal(wayOf(offer(ready), 'folder', 'upload'), ready);
  assert.equal(wayOf(offer(way({ upload: false })), 'folder', 'upload'), null);
  assert.equal(wayOf(offer(way({ ready: false })), 'folder'), null);
  assert.equal(wayOf(null, 'folder'), null);
  assert.equal(allows(null), false);
  assert.equal(allows(offer(way({ ready: false, why_not: 'off' }))), false);
  assert.equal(allows(offer(way({ ready: false, why_not: 'no_sftp' })), 'upload'), true);
  assert.equal(allows(offer(way({ upload: false })), 'upload'), false);
  assert.equal(whyNone(offer(way({ ready: false, why_not: 'needs_setup' }), way({ way: 'drive' }))), null);
  assert.equal(whyNone(offer(way({ way: 'clipboard', ready: false, why_not: 'host_refuses' }), way({ ready: false, why_not: 'needs_setup' }))), 'needs_setup');
  assert.equal(whyNone(offer(way({ way: 'clipboard', ready: false, why_not: 'connecting' }), way({ ready: false, why_not: 'needs_setup' }))), 'connecting');
  assert.equal(whyNone(offer()), 'off');
});

test('what the other computer has to download', () => {
  assert.equal(copiedText({ offer: '1', way: 'clipboard', count: 3, names: ['a', 'b', 'c'], bytes: 2.1e9 }, 'fin-01'), '3 files copied on fin-01 · 2.1 GB');
  assert.equal(copiedText({ offer: '1', way: 'drive', count: 1, names: ['out.pdf'], bytes: null }, 'fin-01'), '1 file saved on fin-01');
  // Each file saved on the drive is an offer of its own: a folder's are one.
  const saved = (offer: string, name: string, bytes: number | null = 10) => ({ offer, way: 'drive' as const, count: 1, names: [name], bytes });
  const shown = offeredOf([saved('1', 'photos/a.jpg'), saved('2', 'b.pdf', null), saved('3', 'photos/c.jpg')]);
  assert.deepEqual(shown.map((o) => [o.offers, o.count, o.names, o.bytes]), [
    [['1', '3'], 2, ['photos/a.jpg', 'photos/c.jpg'], 20],
    [['2'], 1, ['b.pdf'], null],
  ]);
});

test('a path in its parts, and a name in a folder', () => {
  assert.deepEqual(crumbs('/'), [{ name: '/', path: '/' }]);
  assert.deepEqual(crumbs('/home/alice/').map((c) => c.path), ['/', '/home', '/home/alice']);
  assert.equal(inside('/', 'etc'), '/etc');
  assert.equal(inside('/home/alice', 'a b'), '/home/alice/a b');
});

test('a transfer that has hardly moved says no speed and no time left', () => {
  assert.equal(stateText(move({ state: 'going', done: 20, total: 300, rate: 3.299270719763974, left: 79440 }), 'web-01'), '20 bytes of 300 bytes');
});
