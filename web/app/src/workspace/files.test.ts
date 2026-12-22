// A terminal's file transfers in the app: where an upload goes, what a download
// is saved as, a row's progress, the reason a refusal gives, what a target's setting allows, and
// a row of the element's transfer (embed-terminal-files; the queue behind the server's limit of
// transfers at once is the element's, @salsa/elements' files.test.ts).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ApiError } from '@salsa/api';

import { allows, baseName, percent, reasonOf, transferOf, uploadPath } from './files.ts';

test('a file transfer goes where its fields say, in the target\'s home folder unless a folder is given', () => {
  assert.equal(uploadPath('', 'notes.txt'), 'notes.txt');
  assert.equal(uploadPath('  ', 'notes.txt'), 'notes.txt');
  assert.equal(uploadPath('/tmp', 'notes.txt'), '/tmp/notes.txt');
  assert.equal(uploadPath('/tmp/', 'notes.txt'), '/tmp/notes.txt');
  assert.equal(uploadPath('work', 'a b.txt'), 'work/a b.txt');
  assert.equal(baseName('/var/log/syslog'), 'syslog');
  assert.equal(baseName('notes.txt'), 'notes.txt');
  assert.equal(baseName('/srv/dir/'), 'dir');
  assert.equal(baseName('/'), 'file');
});

test('a file transfer shows its progress, and a refusal its reason', () => {
  assert.equal(percent(0, 0), 100);
  assert.equal(percent(1, 3), 33);
  assert.equal(percent(5, 4), 100);
  const refused = new ApiError(403, 'forbidden', 'uploads to dev-ssh are off: it allows downloads alone', false, null);
  assert.equal(reasonOf(refused, 'the connection broke'), 'uploads to dev-ssh are off: it allows downloads alone');
  assert.equal(reasonOf(new TypeError('Failed to fetch'), 'the connection broke'), 'the connection broke');
  assert.equal(reasonOf(new ApiError(502, 'internal', '', false, null), 'x'), 'x');
});

test('a target\'s file transfers setting allows its directions', () => {
  assert.deepEqual(
    (['both', 'upload', 'download', 'off'] as const).map((m) => [allows(m, 'upload'), allows(m, 'download')]),
    [
      [true, true],
      [true, false],
      [false, true],
      [false, false],
    ],
  );
});

test("a row says the element's transfer: its name, its progress, and a failure's reason", () => {
  const d = { id: 3, direction: 'upload', session: 's-1', path: '/home/u/a b.txt', state: 'going', done: 1, total: 4, error: null, file: null } as const;
  assert.deepEqual(transferOf(d, 'broke', 'big'), { id: 3, direction: 'upload', name: 'a b.txt', state: { kind: 'going', done: 1, total: 4 } });
  assert.deepEqual(transferOf({ ...d, state: 'waiting' }, 'broke', 'big').state, { kind: 'waiting' });
  assert.deepEqual(transferOf({ ...d, state: 'done' }, 'broke', 'big').state, { kind: 'done', path: '/home/u/a b.txt' });
  assert.deepEqual(transferOf({ ...d, state: 'cancelled' }, 'broke', 'big').state, { kind: 'cancelled' });
  const failed = (code: string, message: string) => transferOf({ ...d, state: 'failed', error: { code, message } }, 'broke', 'big').state;
  assert.deepEqual(failed('forbidden', 'uploads to t are off'), { kind: 'failed', message: 'uploads to t are off' });
  assert.deepEqual(failed('too_large', 'over'), { kind: 'failed', message: 'big' });
  assert.deepEqual(failed('file_source', 'TypeError: network error'), { kind: 'failed', message: 'broke' });
});
