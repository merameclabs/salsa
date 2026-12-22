// tsc's declarations of a package's sources, `@internal` members stripped: the build's
// dist/types (build-package.mjs) and the API report's input (api-report.mjs) are the same run.

import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** Runs tsc on the package at `pkgDir`, its `src` the root, into `outDir`: spawnSync's result.
 * `project`: the tsconfig to run (the package's own by default). */
export function emitDeclarations(pkgDir, outDir, spawnOptions, project = pkgDir) {
  const tsc = path.join(web, 'node_modules', '.bin', 'tsc');
  const args = ['-p', project, '--declaration', '--emitDeclarationOnly', '--noEmit', 'false', '--stripInternal',
    '--outDir', outDir, '--rootDir', path.join(pkgDir, 'src')];
  return spawnSync(tsc, args, spawnOptions);
}

/** The relative specifiers of a declaration file's import and export declarations, in order. */
function specifiers(text) {
  const found = [];
  const rx = /^\s*(?:import|export)\b[^'"]*?\bfrom\s*['"](\.{1,2}\/[^'"]+)['"]/gm;
  for (let m = rx.exec(text); m !== null; m = rx.exec(text)) found.push(m[1]);
  return found;
}

/** A specifier's declaration file, relative to the output root. */
function declarationOf(fromFile, spec) {
  const target = path.posix.normalize(path.posix.join(path.posix.dirname(fromFile), spec));
  const base = target.replace(/\.(?:d\.)?(?:ts|js|mts|mjs)$/, '');
  return `${base}.d.ts`;
}

/** The declaration files under `out` (tsc's output) that `entries` reach (`index.d.ts`…): each
 * entry, then every file a relative specifier of its import and export declarations names,
 * depth-first in the order they appear, each file once: `[file, its text]`, `file` relative to
 * `out`. These are a package's public declarations: its API report is their text (api-report.mjs),
 * and its tarball carries them and no others (pack-packages.mjs). Throws on a file that is reached
 * and isn't there. */
export function reachedDeclarations(out, entries) {
  const visited = [];
  const seen = new Set();
  const visit = (file) => {
    if (seen.has(file)) return;
    seen.add(file);
    const full = path.join(out, file);
    if (!existsSync(full)) throw new Error(`${file} is reached from the entry but tsc emitted no such file`);
    const text = readFileSync(full, 'utf8');
    visited.push([file, text]);
    for (const spec of specifiers(text)) visit(declarationOf(file, spec));
  };
  for (const entry of entries) visit(entry);
  return visited;
}
