// The list elements' pager (ui.ts): the newest ask wins, Show more keeps the query it listed with,
// a list shown stays until a new answer comes, and a failure is said in words.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Pager, failureText, staying } from './ui.ts';

interface Ask {
  readonly query: string;
  readonly cursor: string | null;
  readonly signal: AbortSignal;
  resolve(page: { items: string[]; next_cursor: string | null }): void;
  reject(error: unknown): void;
}

function pager(): { pager: Pager<string, string>; asks: Ask[]; changes: () => number } {
  const asks: Ask[] = [];
  let changes = 0;
  const p = new Pager<string, string>(
    (query, cursor, signal) =>
      new Promise((resolve, reject) => {
        asks.push({ query, cursor, signal, resolve, reject });
      }),
    () => {
      changes += 1;
    },
  );
  return { pager: p, asks, changes: () => changes };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test('a later answer to an older ask is dropped, and the older ask is aborted', async () => {
  const { pager: p, asks } = pager();
  p.load('a');
  p.load('ab');
  assert.equal(asks[0]!.signal.aborted, true);
  asks[1]!.resolve({ items: ['ab-1'], next_cursor: null });
  await settle();
  asks[0]!.resolve({ items: ['a-1', 'a-2'], next_cursor: 'c' });
  await settle();
  assert.equal(p.state, 'ready');
  assert.deepEqual(p.items, ['ab-1']);
  assert.equal(p.query, 'ab');
  assert.equal(p.next, null);
});

test('a list shown stays, with its query, until the new answer comes', async () => {
  const { pager: p, asks } = pager();
  p.load('');
  asks[0]!.resolve({ items: ['x', 'y'], next_cursor: null });
  await settle();
  p.load('y');
  assert.equal(p.state, 'ready');
  assert.deepEqual(p.items, ['x', 'y']);
  assert.equal(p.query, '');
  asks[1]!.resolve({ items: ['y'], next_cursor: null });
  await settle();
  assert.deepEqual(p.items, ['y']);
  assert.equal(p.query, 'y');
});

test('Show more asks with the cursor and the query it listed with, and adds the page', async () => {
  const { pager: p, asks } = pager();
  p.load('dev');
  asks[0]!.resolve({ items: ['dev-1'], next_cursor: 'k1' });
  await settle();
  p.showMore();
  assert.equal(p.more, true);
  // A second press while it is on its way asks nothing.
  p.showMore();
  assert.equal(asks.length, 2);
  assert.equal(asks[1]!.query, 'dev');
  assert.equal(asks[1]!.cursor, 'k1');
  asks[1]!.resolve({ items: ['dev-2'], next_cursor: null });
  await settle();
  assert.equal(p.more, false);
  assert.deepEqual(p.items, ['dev-1', 'dev-2']);
  assert.equal(p.next, null);
  p.showMore();
  assert.equal(asks.length, 2);
});

test('Show more pages a list whose query is null, as <salsa-recordings> lists', async () => {
  const asks: Array<{ query: null; cursor: string | null; resolve(page: { items: string[]; next_cursor: string | null }): void }> = [];
  const p = new Pager<null, string>(
    (query, cursor) => new Promise((resolve) => asks.push({ query, cursor, resolve })),
    () => undefined,
  );
  // Before a first answer, there is nothing to page.
  p.showMore();
  assert.equal(asks.length, 0);
  p.load(null);
  asks[0]!.resolve({ items: ['r1'], next_cursor: 'k1' });
  await settle();
  p.showMore();
  assert.equal(asks.length, 2);
  assert.equal(asks[1]!.query, null);
  assert.equal(asks[1]!.cursor, 'k1');
  asks[1]!.resolve({ items: ['r2'], next_cursor: null });
  await settle();
  assert.deepEqual(p.items, ['r1', 'r2']);
});

test('Show more waits while a first page is on its way: the newer read wins, its pages never mixed', async () => {
  const { pager: p, asks } = pager();
  p.load('');
  asks[0]!.resolve({ items: ['t-1'], next_cursor: 'k1' });
  await settle();
  // A new search (or a refresh) is asked; Show more, pressed before it answers, asks nothing and
  // leaves the search on its way.
  p.load('slow');
  assert.equal(p.reloading, true);
  assert.equal(p.showMore(), false);
  assert.equal(asks.length, 2);
  assert.equal(asks[1]!.signal.aborted, false);
  asks[1]!.resolve({ items: ['slow-1'], next_cursor: 'k2' });
  await settle();
  assert.equal(p.reloading, false);
  assert.deepEqual(p.items, ['slow-1']);
  assert.equal(p.query, 'slow');
  // Then Show more pages the new list, with its own cursor.
  assert.equal(p.showMore(), true);
  assert.equal(asks[2]!.query, 'slow');
  assert.equal(asks[2]!.cursor, 'k2');
  asks[2]!.resolve({ items: ['slow-2'], next_cursor: null });
  await settle();
  assert.deepEqual(p.items, ['slow-1', 'slow-2']);
});

test('a first page asked while Show more is on its way drops its page', async () => {
  const { pager: p, asks } = pager();
  p.load('');
  asks[0]!.resolve({ items: ['a-1'], next_cursor: 'k1' });
  await settle();
  p.showMore();
  p.load('');
  assert.equal(asks[1]!.signal.aborted, true);
  assert.equal(p.more, false);
  asks[1]!.resolve({ items: ['a-2 of the old read'], next_cursor: null });
  asks[2]!.resolve({ items: ['b-1'], next_cursor: 'k9' });
  await settle();
  assert.deepEqual(p.items, ['b-1']);
  assert.equal(p.next, 'k9');
});

test('a failed first page ends the reload', async () => {
  const { pager: p, asks } = pager();
  p.load('');
  asks[0]!.resolve({ items: ['a'], next_cursor: 'k1' });
  await settle();
  p.load('x');
  asks[1]!.reject(new Error('down'));
  await settle();
  assert.equal(p.reloading, false);
  assert.equal(p.state, 'error');
});

test('a failure is the error state, in the words of its message', async () => {
  const { pager: p, asks } = pager();
  p.load('');
  assert.equal(p.state, 'loading');
  asks[0]!.reject(new Error('The server is busy.'));
  await settle();
  assert.equal(p.state, 'error');
  assert.equal(p.error, 'The server is busy.');
  assert.equal(failureText('plain words'), 'plain words');
  assert.equal(failureText(undefined), 'It failed.');
});

test('stop drops what is on its way', async () => {
  const { pager: p, asks, changes } = pager();
  p.load('');
  p.stop();
  assert.equal(asks[0]!.signal.aborted, true);
  assert.equal(p.state, 'idle');
  const before = changes();
  asks[0]!.resolve({ items: ['late'], next_cursor: null });
  await settle();
  assert.equal(changes(), before);
  assert.deepEqual(p.items, []);
});

// arrange()'s choice of the nodes that stay where they are (the rest move): as many as can, and
// always the one with the focus, since a node moved in the DOM loses it.
test('nodes already in order all stay', () => {
  assert.deepEqual(staying([0, 1, 2, 3], -1), [0, 1, 2, 3]);
  assert.deepEqual(staying([0, 1, 2, 3], 2), [0, 1, 2, 3]);
  assert.deepEqual(staying([], -1), []);
});

test('a reorder moves as few nodes as it can', () => {
  // [C, A, B] wanted as [A, B, C]: C moves, A and B stay.
  assert.deepEqual(staying([2, 0, 1], -1), [1, 2]);
  assert.deepEqual(staying([1, 0, 3, 2], -1).length, 2);
});

test('the node with the focus always stays, and the others are chosen around it', () => {
  // [C, A, B] wanted as [A, B, C] with the focus on C: A and B move instead.
  assert.deepEqual(staying([2, 0, 1], 0), [0]);
  assert.deepEqual(staying([3, 0, 1, 2, 4], 0), [0, 4]);
  const kept = staying([1, 0, 3, 2], 1);
  assert.equal(kept.length, 2);
  assert.equal(kept[0], 1);
});
