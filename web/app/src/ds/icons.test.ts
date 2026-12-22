// The icons' data is what web/scripts/icons.mjs makes of the vendored files, and their licence is
// beside them.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import * as icons from './icons.ts';

test('icons.ts is what the script makes of ds/icons/*.svg', () => {
  const script = fileURLToPath(new URL('../../../scripts/icons.mjs', import.meta.url));
  const made = execFileSync(process.execPath, [script, '--print'], { encoding: 'utf8' });
  assert.equal(readFileSync(new URL('./icons.ts', import.meta.url), 'utf8'), made, 'run node web/scripts/icons.mjs');
});

test('each vendored file is an icon, and the set has its licence', () => {
  const files = readdirSync(new URL('./icons/', import.meta.url)).filter((f) => f.endsWith('.svg'));
  assert.equal(Object.keys(icons).length, files.length);
  for (const shapes of Object.values(icons)) assert.ok(shapes.length > 0);
  assert.match(readFileSync(new URL('./icons/LICENSE', import.meta.url), 'utf8'), /^ISC License/);
});

test('the gallery shows every icon', () => {
  const gallery = readFileSync(new URL('../views/gallery.tsx', import.meta.url), 'utf8');
  const shown = /const ICONS = Object\.entries\(\{([^}]*)\}\);/.exec(gallery)?.[1];
  assert.ok(shown !== undefined, 'views/gallery.tsx has no ICONS list');
  assert.deepEqual(shown.split(',').map((name) => name.trim()).sort(), Object.keys(icons).sort(), "add the icon to the gallery's ICONS");
});
