// Folders' paths (folders.ts): their parts, what a typed path is, and a refused removal's words.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { crumbs, holdsOf, joined, nameOf, parentOf, pathOf, pathProblem } from './folders.ts';

test("a folder's path is its parent's and its name", () => {
  assert.equal(parentOf('floor-3/east'), 'floor-3');
  assert.equal(parentOf('floor-3'), '');
  assert.equal(parentOf(''), '');
  assert.equal(nameOf('floor-3/east'), 'east');
  assert.equal(nameOf('floor-3'), 'floor-3');
  assert.equal(joined('', 'floor-3'), 'floor-3');
  assert.equal(joined('floor-3', 'east'), 'floor-3/east');
  assert.deepEqual(crumbs(''), []);
  assert.deepEqual(crumbs('a/b/c'), [
    { path: 'a', name: 'a' },
    { path: 'a/b', name: 'b' },
    { path: 'a/b/c', name: 'c' },
  ]);
});

test('a typed path is trimmed of its spaces and its end slashes, and refused with the reason', () => {
  assert.equal(pathOf('  /floor-3/east/ '), 'floor-3/east');
  assert.equal(pathProblem('floor-3/east'), null);
  assert.equal(pathProblem(' floor-3/ '), null);
  assert.equal(pathProblem(''), 'folder.path.empty');
  assert.equal(pathProblem(' / '), 'folder.path.empty');
  assert.equal(pathProblem('Floor-3'), 'folder.path.name');
  assert.equal(pathProblem('floor 3'), 'folder.path.name');
  assert.equal(pathProblem('floor-3//east'), 'folder.path.name');
  assert.equal(pathProblem('-floor'), 'folder.path.name');
  assert.equal(pathProblem(`f${'a'.repeat(62)}`), null);
  assert.equal(pathProblem(`f${'a'.repeat(63)}`), 'folder.path.name');
  assert.equal(pathProblem('a/b/c/d/e/f/g/h'), null);
  assert.equal(pathProblem('a/b/c/d/e/f/g/h/i'), 'folder.path.deep');
});

test("a refused removal's words say what the folder holds", () => {
  assert.deepEqual(holdsOf('folder floor-3 holds 3 targets and 1 folder: remove it with contents=true to remove its folders too and put its targets in no folder'), {
    targets: 3,
    groups: 1,
  });
  assert.deepEqual(holdsOf('folder a/b holds 1 target and 0 folders: …'), { targets: 1, groups: 0 });
  assert.equal(holdsOf('folder a changed since its ETag was read'), null);
});
