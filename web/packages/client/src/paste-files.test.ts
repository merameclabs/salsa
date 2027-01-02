// A paste on a desktop after files were offered to its clipboard.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { FileMove } from './file-transfers.ts';
import { PasteFiles } from './paste-files.ts';

/** The page's transfers, each as [its number, its state]. */
const list = (...moves: (readonly [number, FileMove['state']])[]): FileMove[] =>
  moves.map(([id, state]) => ({ id, state, direction: 'upload', way: 'clipboard', name: 'a.txt', count: 1, offer: null, path: null, done: 0, total: 1, rate: null, left: null, error: null, failed: [] }));

/** Files go on the remote clipboard as transfer `id`. */
function offer(rule: PasteFiles, id = 1): void {
  rule.moved(list([id, 'queued']));
  rule.moved(list([id, 'waiting']));
}

test('files offered to the remote clipboard are pasted until this computer’s clipboard has something new', () => {
  const rule = new PasteFiles();
  assert.ok(rule.sends({ text: 'before' }));
  offer(rule);
  assert.equal(rule.sends({ text: 'before' }), false);
  assert.equal(rule.sends({ text: 'before' }), false, 'pasted twice');
  assert.ok(rule.sends({ text: 'after!' }), 'copied since');
  assert.ok(rule.sends({ text: 'before' }), 'the files are no longer there');
});

test('a copy on the remote computer replaces the files', () => {
  const rule = new PasteFiles();
  offer(rule);
  rule.copiedThere({ text: 'there' });
  assert.ok(rule.sends({ text: 'there' }));
});

test('files copied on the remote computer are pasted there, not text this computer had before', () => {
  const rule = new PasteFiles();
  // Never seen here before, and seen at an earlier paste: older than the copy, either way.
  rule.copiedThere();
  assert.equal(rule.sends({ text: 'old' }), false);
  assert.equal(rule.sends({ text: 'old' }), false, 'pasted twice');
  rule.copiedThere();
  rule.left();
  assert.equal(rule.sends({ text: 'old' }), false, 'the person was elsewhere, and copied nothing');
  // Copied here since: it is the newest.
  rule.left();
  assert.ok(rule.sends({ text: 'new' }));
  assert.ok(rule.sends({ text: 'new' }));
});

test('text copied on the remote computer wins over older text here, and goes back as it came', () => {
  const rule = new PasteFiles();
  assert.ok(rule.sends({ text: 'old' }));
  rule.copiedThere({ text: 'there' });
  // The browser refused to put it on this computer's clipboard.
  assert.equal(rule.sends({ text: 'old' }), false);
  rule.copiedThere({ text: 'there' });
  assert.ok(rule.sends({ text: 'there' }), 'it took it');
  rule.copiedThere();
  rule.left();
  assert.equal(rule.sends({ text: 'there' }), false, 'files were copied after it');
});

test('files tried again are pasted as the first time, whatever this computer’s clipboard has', () => {
  const rule = new PasteFiles();
  offer(rule);
  // A text copied there takes their place, and this computer's clipboard takes it.
  rule.copiedThere({ text: 'there' });
  rule.moved(list([1, 'failed']));
  rule.moved(list([1, 'queued']));
  // (The request for it broke once.)
  rule.moved(list([1, 'retrying']));
  rule.moved(list([1, 'queued']));
  rule.moved(list([1, 'waiting']));
  assert.equal(rule.sends({ text: 'there' }), false);
  rule.moved(list([1, 'going']));
  rule.moved(list([1, 'done']));
  assert.equal(rule.sends({ text: 'there' }), false, 'pasted twice');
  assert.ok(rule.sends({ text: 'new' }));
  // Read again once they were there: no new offer, and what was sent since is the newest.
  rule.moved(list([1, 'going']));
  assert.ok(rule.sends({ text: 'newer' }));
});

test('an older transfer tried again is the newest offer', () => {
  const rule = new PasteFiles();
  rule.moved(list([1, 'failed'], [2, 'waiting']));
  assert.equal(rule.sends({ text: 'old' }), false);
  rule.copiedThere({ text: 'there' });
  rule.moved(list([1, 'queued'], [2, 'failed']));
  rule.moved(list([1, 'waiting'], [2, 'failed']));
  assert.equal(rule.sends({ text: 'there' }), false);
  rule.moved(list([1, 'cancelled'], [2, 'failed']));
  assert.ok(rule.sends({ text: 'there' }), 'no files there any more');
});

test('files that fail because something was copied there leave that copy the newest', () => {
  const rule = new PasteFiles();
  assert.ok(rule.sends({ text: 'old' }));
  offer(rule);
  rule.copiedThere({ text: 'there' });
  rule.moved(list([1, 'failed']));
  // The browser refused to put it on this computer's clipboard.
  assert.equal(rule.sends({ text: 'old' }), false);
});

test('a paste the page sends by itself is the newest', () => {
  const rule = new PasteFiles();
  offer(rule);
  rule.sent();
  assert.ok(rule.sends({ text: 'x' }));
});
