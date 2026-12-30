import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { outdated } from './needs.mjs';

test('what the typecheck and the unit tests read is made again when it is missing or a source is newer, and only then', () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'needs-'));
  try {
    const at = (name: string, seconds: number) => utimesSync(path.join(root, name), seconds, seconds);
    mkdirSync(path.join(root, 'src/deep'), { recursive: true });
    for (const name of ['src/deep/a.ts', 'src/a.test.ts', 'made']) writeFileSync(path.join(root, name), '');
    const settle = () => {
      for (const name of ['src/deep/a.ts', 'src/a.test.ts', 'src/deep', 'src']) at(name, 100);
      at('made', 200);
    };
    const stale = (made = 'made') => outdated(path.join(root, made), [path.join(root, 'src')]);
    settle();
    assert.equal(stale(), false);
    assert.equal(stale('missing'), true);
    at('src/a.test.ts', 300);
    assert.equal(stale(), false, 'a unit test is in no declaration');
    at('src/deep/a.ts', 300);
    assert.equal(stale(), true);
    settle();
    rmSync(path.join(root, 'src/deep/a.ts'));
    assert.equal(stale(), true, 'a source that went');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
