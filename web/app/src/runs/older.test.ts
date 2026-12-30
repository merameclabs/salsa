// The Runs view's older pages (older.ts), against a server that takes a cursor and one that
// refuses it.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ApiError, type Run } from '@salsa/api';

import { type List, type Page, olderPage } from './older.ts';

const REFUSED = new ApiError(400, 'invalid_request', 'cursor belongs to another query', false, [{ in: 'query', name: 'cursor', detail: 'belongs to another query' }]);
const AWAY = new ApiError(503, 'store_away', 'try again', true, null);

const page = (ids: string[], next_cursor: string | null): Page => ({ items: ids.map((id) => ({ id }) as Run), next_cursor });

/** A server that answers with `answers` in turn; `asked` are the queries it got. */
function server(...answers: (Page | Error)[]) {
  const asked: unknown[] = [];
  const list: List = async (query) => {
    asked.push(query);
    const answer = answers.shift();
    if (answer === undefined) throw new Error('asked once too often');
    if (answer instanceof Error) throw answer;
    return answer;
  };
  return { asked, list };
}

const ids = (p: Page) => p.items.map((r) => r.id);

test('the next page is read by its cursor', async () => {
  const s = server(page(['c'], 'n2'));
  const got = await olderPage(s.list, 'n1', new Set(['a', 'b']));
  assert.deepEqual([ids(got), got.next_cursor, s.asked], [['c'], 'n2', [{ ended: true, cursor: 'n1' }]]);
});

test('a refused cursor has the list read again from its start, to the first run the page has not', async () => {
  const s = server(REFUSED, page(['a', 'b'], 'm1'), page(['c', 'd'], 'm2'));
  const got = await olderPage(s.list, 'old', new Set(['a', 'b']));
  assert.deepEqual([ids(got), got.next_cursor], [['a', 'b', 'c', 'd'], 'm2']);
  assert.deepEqual(s.asked, [{ ended: true, cursor: 'old' }, { ended: true, limit: 200 }, { ended: true, limit: 200, cursor: 'm1' }]);
  // The end of the list, with nothing the page hasn't, ends it too.
  const all = await olderPage(server(REFUSED, page(['a'], null)).list, 'old', new Set(['a']));
  assert.equal(all.next_cursor, null);
});

test('it is read again once, and any other failure is told', async () => {
  await assert.rejects(olderPage(server(REFUSED, page(['a'], 'm1'), REFUSED).list, 'old', new Set(['a'])), REFUSED);
  const s = server(AWAY);
  await assert.rejects(olderPage(s.list, 'n1', new Set()), AWAY);
  assert.equal(s.asked.length, 1);
});
