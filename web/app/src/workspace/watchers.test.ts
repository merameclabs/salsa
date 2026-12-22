// The watchers' line a session shows: the old page's
// test of its line, under its title (`45.web.unit-required` names it).

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { WatchersDetail } from '@salsa/client';

import { watchersText } from './watchers.ts';

type Role = 'controller' | 'viewer';

/** A detail of `names` with `roles`, `you` the 1-based number of this attachment, `count` attached. */
function w(names: string[], roles: Role[], you: number, count = names.length): WatchersDetail {
  return {
    count,
    participants: names.map((name, i) => ({ number: i + 1, name, role: roles[i]!, you: i + 1 === you })),
    joined: [],
  };
}

test('the watchers line names everyone, marks control and you, and hides when alone', () => {
  assert.equal(watchersText(w(['dev', 'dev'], ['controller', 'viewer'], 1)), 'Watching (2): dev (in control, you), dev');
  assert.equal(watchersText(w(['dev', 'dev'], ['controller', 'viewer'], 2)), 'Watching (2): dev (in control), dev (you)');
  assert.equal(
    watchersText(w(['Ann', 'Bo', 'Cy'], ['viewer', 'controller', 'viewer'], 3)),
    'Watching (3): Ann, Bo (in control), Cy (you)',
  );
  // More than are listed.
  assert.equal(watchersText(w(['a', 'b'], ['viewer', 'viewer'], 2, 70)), 'Watching (70): a, b (you) and 68 more');
  // Alone, or none yet: hidden.
  assert.equal(watchersText(w(['dev'], ['controller'], 1)), null);
  assert.equal(watchersText(null), null);
  // A name is text: markup stays as it is.
  assert.equal(watchersText(w(['<b>x</b>', 'y'], ['controller', 'viewer'], 1)), 'Watching (2): <b>x</b> (in control, you), y');
});
