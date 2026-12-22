// What the target picker offers (runs/target-options.ts): the word asked for, recent targets first,
// a skill's targets alone, each name once and none excluded.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Pickable, pickOptions, searchTerm, typedName } from './target-options.ts';

const ssh = (name: string): Pickable => ({ name, kind: 'ssh', host: null });
const names = (o: { readonly target: Pickable }[]) => o.map((x) => x.target.name);

test('the term is the name typed, lowercased; nothing a name can hold asks nothing', () => {
  assert.equal(searchTerm('  ZZ-4999 '), 'zz-4999');
  assert.equal(searchTerm('   '), '');
  assert.equal(searchTerm('two words'), null);
  assert.equal(searchTerm('a%b'), null);
  assert.equal(searchTerm('x'.repeat(63)), 'x'.repeat(63));
  assert.equal(searchTerm('x'.repeat(64)), null);
});

test('with nothing typed: the recent ones, then the first page, each once', () => {
  const o = pickOptions({ term: '', recent: [ssh('b'), ssh('z')], first: [ssh('a'), ssh('b'), ssh('c')], found: [], only: null });
  assert.deepEqual(names(o), ['b', 'z', 'a', 'c']);
  assert.deepEqual(
    o.map((x) => x.recent),
    [true, true, false, false],
  );
});

test('typed: the recent ones that match, then what the server found', () => {
  const o = pickOptions({ term: 'zz-49', recent: [ssh('zz-4999'), ssh('dev')], first: [ssh('a')], found: [ssh('zz-4900'), ssh('zz-4999')], only: null });
  assert.deepEqual(names(o), ['zz-4999', 'zz-4900']);
});

test('an answer for an older term is matched against the term now', () => {
  const o = pickOptions({ term: 'zz-49', recent: [], first: [], found: [ssh('zz-4000'), ssh('zz-4901')], only: null });
  assert.deepEqual(names(o), ['zz-4901']);
});

test('a skill\'s targets are all it offers, its recent ones first', () => {
  const only = [ssh('dev-ssh'), ssh('lab-ssh')];
  const o = pickOptions({ term: '', recent: [ssh('lab-ssh'), ssh('prod-ssh')], first: [ssh('a')], found: [ssh('b')], only });
  assert.deepEqual(names(o), ['lab-ssh', 'dev-ssh']);
  assert.deepEqual(names(pickOptions({ term: 'dev', recent: [], first: [], found: [], only })), ['dev-ssh']);
});

test('excluded names and a term no name holds offer nothing of them', () => {
  assert.deepEqual(names(pickOptions({ term: '', recent: [ssh('a')], first: [ssh('a'), ssh('b')], found: [], only: null, exclude: ['a'] })), ['b']);
  assert.deepEqual(pickOptions({ term: null, recent: [ssh('a')], first: [ssh('a')], found: [], only: null }), []);
});

test('a name typed in full: known when a list read has it, asked for when not, refused when no target can be it', () => {
  const read = [[ssh('a'), ssh('zz-4999')], [ssh('b')]];
  assert.deepEqual(typedName(' ZZ-4999 ', read, null), { kind: 'known', name: 'zz-4999' });
  assert.deepEqual(typedName('b', read, null), { kind: 'known', name: 'b' });
  // Not read yet: the server says (target_get).
  assert.deepEqual(typedName('zz-49', read, null), { kind: 'ask', name: 'zz-49' });
  // No name can hold it: refused with no question.
  assert.deepEqual(typedName('zz-49 zz', read, null), { kind: 'refused' });
  assert.deepEqual(typedName('x'.repeat(64), read, null), { kind: 'refused' });
  assert.deepEqual(typedName('  ', read, null), { kind: 'refused' });
  // A skill's targets: those alone, whatever else was read.
  assert.deepEqual(typedName('zz-4999', read, [ssh('zz-4999')]), { kind: 'known', name: 'zz-4999' });
  assert.deepEqual(typedName('a', read, [ssh('zz-4999')]), { kind: 'refused' });
});
