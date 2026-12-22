import assert from 'node:assert/strict';
import { test } from 'node:test';

import { actWords } from './acts.ts';

test("an agent's act in a watcher's words: a click's button and count, a chord by its name, typing as a count", () => {
  assert.equal(actWords({ type: 'Act', kind: 'click', x: 1, y: 2, button: 1, count: 1 }), 'Click');
  assert.equal(actWords({ type: 'Act', kind: 'click', x: 1, y: 2, button: 1, count: 2 }), 'Double-click');
  assert.equal(actWords({ type: 'Act', kind: 'click', x: 1, y: 2, button: 4, count: 1 }), 'Right click');
  assert.equal(actWords({ type: 'Act', kind: 'click', x: 1, y: 2, button: 2, count: 3 }), 'Middle triple-click');
  assert.equal(actWords({ type: 'Act', kind: 'down', x: 1, y: 2, button: 1 }), 'Press');
  assert.equal(actWords({ type: 'Act', kind: 'up', x: 1, y: 2, button: 4 }), 'Right release');
  assert.equal(actWords({ type: 'Act', kind: 'scroll', x: 1, y: 2, dy: 3 }), 'Scroll ↓');
  assert.equal(actWords({ type: 'Act', kind: 'scroll', x: 1, y: 2, dx: -1, dy: -3 }), 'Scroll ↑←');
  assert.equal(actWords({ type: 'Act', kind: 'key', keys: 'Ctrl+S' }), 'Ctrl+S');
  assert.equal(actWords({ type: 'Act', kind: 'key_down', keys: 'Shift' }), 'Shift down');
  assert.equal(actWords({ type: 'Act', kind: 'type', count: 5 }), 'typed 5 characters');
  assert.equal(actWords({ type: 'Act', kind: 'type', count: 1 }), 'typed 1 character');
  assert.equal(actWords({ type: 'Act', kind: 'type_secret' }), 'typed a secret');
  assert.equal(actWords({ type: 'Act', kind: 'target', x: 1, y: 2 }), null);
});
