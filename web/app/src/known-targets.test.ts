// The kinds home's lists said (known-targets.ts): what a tab opened from them starts with.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { forgetTargets, knownKind, noteTargets } from './known-targets.ts';

test('a listed target is known by its kind, the newest read winning, and an unlisted one is not', () => {
  forgetTargets();
  assert.equal(knownKind('a'), null);
  noteTargets([
    { name: 'a', kind: 'ssh' },
    { name: 'b', kind: 'vnc' },
  ]);
  assert.equal(knownKind('a'), 'ssh');
  assert.equal(knownKind('b'), 'vnc');
  noteTargets([{ name: 'a', kind: 'rdp' }]);
  assert.equal(knownKind('a'), 'rdp');
  // A kind this page doesn't know of is no kind: the tab asks `target_get` first.
  noteTargets([{ name: 'b', kind: 'telnet' }]);
  assert.equal(knownKind('b'), null);
  forgetTargets();
  assert.equal(knownKind('a'), null);
});
