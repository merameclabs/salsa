// The command palette's matching.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ranked, score, sessionCode, targetTerm } from './match.ts';

test('a text matches each word typed, anywhere, case ignored', () => {
  assert.equal(score('dev-ssh', 'DEV'), 0);
  assert.equal(score('Invite a person', 'invite'), 0);
  assert.equal(score('Invite a person', 'per'), 1);
  assert.equal(score('prod-ssh', 'ssh'), 1);
  assert.equal(score('Type salsa in the window', 'window salsa'), 1);
  assert.equal(score('dev-vnc', 'nc'), 2);
  assert.equal(score('dev-ssh', 'rdp'), null);
  assert.equal(score('Type salsa in the window', 'salsa door'), null);
  assert.equal(score('anything', '   '), 2);
});

test("a target's search asks for the longest word, which the name must hold", () => {
  assert.equal(targetTerm(''), null);
  assert.equal(targetTerm('  '), null);
  assert.equal(targetTerm('dev'), 'dev');
  assert.equal(targetTerm('a dev-ssh x'), 'dev-ssh');
  assert.equal(targetTerm('DEV'), 'dev');
  assert.equal(targetTerm('x'.repeat(128)), 'x'.repeat(128));
  assert.equal(targetTerm('x'.repeat(129)), null);
  assert.equal(targetTerm('é'.repeat(65)), null);
});

test('results come best first, then by kind, then as they came', () => {
  const r = (id: string, score: number, order: number) => ({ id, score, order });
  assert.deepEqual(
    ranked([r('a', 2, 0), r('b', 0, 3), r('c', 0, 1), r('d', 1, 0), r('e', 0, 1)]).map((x) => x.id),
    ['c', 'e', 'b', 'd', 'a'],
  );
});

test("a session's code typed (an RDP target's client name) is found as the start of its id, in either case", () => {
  const id = 's-af04649f391b7c9b75e91fb8';
  assert.equal(sessionCode(id.slice(0, 15)), 's-af04649f391b7');
  assert.equal(sessionCode(' S-AF04649F391B7 '), 's-af04649f391b7');
  assert.equal(sessionCode(id), id);
  for (const other of [id.slice(0, 14), `${id}0`, 's-af04649f391bz', 'dev-ssh', 's-', '']) assert.equal(sessionCode(other), null, other);
});
