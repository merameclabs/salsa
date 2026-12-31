// Recordings' filters, in a time zone that isn't UTC and isn't on the hour.

process.env.TZ = 'Asia/Kolkata';

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { backwards, elsewhereNode, filterOf, filterQuery, firstView, isDay, length, listQuery, NO_FILTER, removedNode, runOf, taskLine, today } from './recordings.ts';

test("a recordings filter becomes the list's query, its days local midnights", () => {
  // Kolkata is UTC+05:30: its midnight is 18:30 UTC the day before.
  assert.equal(new Date(2026, 10, 23).getTimezoneOffset(), -330);
  const filter = filterOf(new URLSearchParams('q=alice&principal=u-1&target=dev-ssh&kind=terminal&from=2026-11-23&to=2026-11-24'));
  assert.deepEqual(filter, { q: 'alice', principal: 'u-1', target: 'dev-ssh', kind: 'terminal', from: '2026-11-23', to: '2026-11-24' });
  assert.deepEqual(listQuery(filter), {
    q: 'alice',
    principal: 'u-1',
    target: 'dev-ssh',
    kind: 'terminal',
    since: '2026-11-22T18:30:00.000Z',
    // The midnight that ends To: the next day's.
    until: '2026-11-24T18:30:00.000Z',
  });
  // One day: from its midnight to the next; a month's end rolls over.
  assert.deepEqual(listQuery({ ...NO_FILTER, from: '2026-11-30', to: '2026-11-30' }), {
    since: '2026-11-29T18:30:00.000Z',
    until: '2026-11-30T18:30:00.000Z',
  });
  // No filter, and what isn't one: an unknown kind, a day that isn't one.
  assert.deepEqual(listQuery(NO_FILTER), {});
  assert.deepEqual(listQuery({ ...NO_FILTER, kind: 'nope', from: '2026-02-30', to: 'today' }), {});
  assert.equal(isDay('2026-02-28'), true);
  assert.equal(isDay('2026-02-29'), false);
  // Empty values are no filter; the URL's query round-trips.
  assert.deepEqual(filterOf(new URLSearchParams('q=&kind=agent')), { ...NO_FILTER, kind: 'agent' });
  assert.equal(filterQuery(filter), 'q=alice&principal=u-1&target=dev-ssh&kind=terminal&from=2026-11-23&to=2026-11-24');
  assert.deepEqual(filterOf(new URLSearchParams(filterQuery(filter))), filter);
  assert.equal(filterQuery(NO_FILTER), '');
  // Lengths and today.
  assert.equal(length(61_234), '1:01');
  assert.equal(length(3_723_000), '1:02:03');
  assert.equal(length(0), '0:00');
  assert.equal(today(new Date(2026, 0, 5)), '2026-01-05');
});

test('a To day before the From day is backwards; the same day, an open end or a non-day is not', () => {
  assert.equal(backwards({ ...NO_FILTER, from: '2026-11-24', to: '2026-11-22' }), true);
  assert.equal(backwards({ ...NO_FILTER, from: '2026-11-23', to: '2026-11-22' }), true);
  assert.equal(backwards({ ...NO_FILTER, from: '2026-11-22', to: '2026-11-22' }), false);
  assert.equal(backwards({ ...NO_FILTER, from: '2026-11-22', to: '2026-11-24' }), false);
  assert.equal(backwards({ ...NO_FILTER, from: '2026-11-24' }), false);
  assert.equal(backwards({ ...NO_FILTER, to: '2026-11-22' }), false);
  assert.equal(backwards({ ...NO_FILTER, from: 'garbage', to: '2026-11-22' }), false);
});

test("a desktop recording plays its video first for an auditor of someone else's, else its forensic replay", () => {
  const quinn = { id: 'u-q', auditor: true };
  assert.equal(firstView(quinn, 'u-a'), 'video');
  // Their own recording, a person who isn't an auditor, and before `me` is read.
  assert.equal(firstView(quinn, 'u-q'), 'forensic');
  assert.equal(firstView({ id: 'u-a', auditor: false }, 'u-b'), 'forensic');
  assert.equal(firstView(null, 'u-b'), 'forensic');
  // What acts for them is theirs too: their agent run, client or connector; what
  // acts for someone else isn't, though its id ends with theirs.
  const run = 'ru-0123456789abcdef01234567';
  assert.equal(firstView(quinn, `${run}/for:u-q`), 'forensic');
  assert.equal(firstView(quinn, 'mc-0123456789abcdef01234567/for:u-q'), 'forensic');
  assert.equal(firstView(quinn, `${run}/for:u-a`), 'video');
  assert.equal(firstView(quinn, `${run}/for:u-aqu-q`), 'video');
  assert.equal(firstView({ id: 'dev', auditor: true }, `${run}/for:dev`), 'forensic');
});

test("a removed node's recording names its node, and whether the bucket has a copy, from the 404's detail", () => {
  const id = 's-34b0315594e77bd04677955b';
  assert.deepEqual(removedNode(`recording ${id} was on node node-3-081d, which was removed (salsa node remove): its file went with that node's spool`), { node: 'node-3-081d', fetch: false });
  assert.deepEqual(
    removedNode(`recording ${id} was on node n1, which was removed (salsa node remove): its file went with that node's spool, and salsa recording fetch puts it back in a spool from [storage]'s bucket`),
    { node: 'n1', fetch: true },
  );
  assert.equal(removedNode('no such recording'), null);
  assert.equal(removedNode(`recording ${id} is on node n1, which is away: it plays again once that node is back`), null);
});

test("another node's recording names its node, from the refusal's detail", () => {
  assert.equal(elsewhereNode('recording s-34b0315594e77bd04677955b is on node n1, and only that node plays it'), 'n1');
  assert.equal(elsewhereNode('recording s-34b0315594e77bd04677955b is on node n1, which is away: it plays again once that node is back'), 'n1');
  assert.equal(elsewhereNode('recording s-1 is on node web-2a3f, and only that node plays it'), 'web-2a3f');
  assert.equal(elsewhereNode('the target can’t be reached'), null);
  assert.equal(elsewhereNode(''), null);
});

test("a run's recording names its run by its principal, and its task takes one short line", () => {
  assert.equal(runOf('ru-20a80c25d2f0bf638ec92828/for:alice'), 'ru-20a80c25d2f0bf638ec92828');
  assert.equal(runOf('alice'), null);
  assert.equal(runOf('agent:ci/for:alice'), null);
  assert.equal(runOf(undefined), null);
  assert.equal(taskLine('  Restart nginx\nand check its log '), 'Restart nginx');
  const long = taskLine('a'.repeat(79) + ' and more');
  assert.equal(long, 'a'.repeat(79) + '…');
  assert.equal(taskLine('a'.repeat(80)), 'a'.repeat(80));
});
