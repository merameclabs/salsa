// sync-dir.mjs: web/dist synced from a build, touching only what differs.

import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync, existsSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

import { syncDir } from './sync-dir.mjs';

function tree(dir: string, files: Record<string, string>): void {
  for (const [p, text] of Object.entries(files)) {
    mkdirSync(path.dirname(path.join(dir, p)), { recursive: true });
    writeFileSync(path.join(dir, p), text);
  }
}

function listing(dir: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const d of readdirSync(dir, { withFileTypes: true, recursive: true })) {
    const p = path.relative(dir, path.join(d.parentPath, d.name)).split(path.sep).join('/');
    out[p] = d.isDirectory() ? '<dir>' : readFileSync(path.join(dir, p), 'utf8');
  }
  return out;
}

function scratch(): { from: string; to: string; done: () => void } {
  const root = mkdtempSync(path.join(tmpdir(), 'sync-dir-test-'));
  return { from: path.join(root, 'from'), to: path.join(root, 'to'), done: () => rmSync(root, { recursive: true, force: true }) };
}

test('an unchanged build leaves every file and directory as it was, mtimes too', () => {
  const { from, to, done } = scratch();
  try {
    const files = { 'app/index.html': '<p>a</p>', 'app/assets/x-1.js': 'x', 'mcp-app/live-view.html': 'lv' };
    tree(from, files);
    tree(to, files);
    const old = new Date('2020-01-01T00:00:00Z');
    for (const p of [...Object.keys(files), 'app', 'app/assets', 'mcp-app', '.']) utimesSync(path.join(to, p), old, old);
    const ino = statSync(to).ino;
    assert.deepEqual(syncDir(from, to), { written: [], removed: [] });
    for (const p of [...Object.keys(files), 'app', 'app/assets', 'mcp-app', '.']) {
      assert.equal(statSync(path.join(to, p)).mtimeMs, old.getTime(), `${p}'s mtime`);
    }
    assert.equal(statSync(to).ino, ino);
  } finally {
    done();
  }
});

test('a changed file is written, a new one added, what is gone removed, and the pages written last', () => {
  const { from, to, done } = scratch();
  try {
    tree(to, { 'app/index.html': 'old page', 'app/assets/x-1.js': 'x1', 'app/assets/same.css': 's', 'index.html': 'the old page', 'assets/old.js': 'o' });
    tree(from, { 'app/index.html': 'new page', 'app/assets/x-2.js': 'x2', 'app/assets/same.css': 's', 'app/frame.html': 'f', 'mcp-app/live-view.html': 'lv' });
    const ino = statSync(to).ino;
    const { written, removed } = syncDir(from, to);
    assert.deepEqual(new Set(written), new Set(['app/assets/x-2.js', 'mcp-app/live-view.html', 'app/index.html', 'app/frame.html']));
    assert.equal(written[0], 'app/assets/x-2.js', `the asset before the pages that load it: ${written}`);
    assert.deepEqual(new Set(removed), new Set(['app/assets/x-1.js', 'index.html', 'assets']));
    assert.deepEqual(listing(to), listing(from));
    assert.equal(statSync(to).ino, ino, 'the directory is kept, not made again');
  } finally {
    done();
  }
});

test('a file where a directory goes, and the other way round, gives way; leftovers of a stopped sync go', () => {
  const { from, to, done } = scratch();
  try {
    tree(to, { 'a': 'a file', 'b/c': 'in b', 'app/.index.html.sync-123': 'half' });
    tree(from, { 'a/inner': 'now a directory', 'b': 'now a file', 'app/index.html': 'p' });
    syncDir(from, to);
    assert.deepEqual(listing(to), listing(from));
  } finally {
    done();
  }
});

test('a destination that does not exist is made; an empty build empties it in place', () => {
  const { from, to, done } = scratch();
  try {
    tree(from, { 'app/index.html': 'p' });
    syncDir(from, to);
    assert.deepEqual(listing(to), { app: '<dir>', 'app/index.html': 'p' });
    rmSync(from, { recursive: true });
    mkdirSync(from);
    const ino = statSync(to).ino;
    assert.deepEqual(syncDir(from, to), { written: [], removed: ['app'] });
    assert.ok(existsSync(to));
    assert.equal(statSync(to).ino, ino);
    assert.deepEqual(listing(to), {});
  } finally {
    done();
  }
});

test('running it twice changes nothing the second time', () => {
  const { from, to, done } = scratch();
  try {
    tree(from, { 'app/index.html': 'p', 'app/assets/x.js': 'x' });
    tree(to, { 'app/index.html': 'q', 'gone.txt': 'g' });
    assert.notDeepEqual(syncDir(from, to), { written: [], removed: [] });
    assert.deepEqual(syncDir(from, to), { written: [], removed: [] });
  } finally {
    done();
  }
});
