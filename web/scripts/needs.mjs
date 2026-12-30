// What the web's typecheck and unit tests read and git doesn't hold, made when it is missing or
// older than its sources: the WASM codecs' glue (codecs.mjs) for both, then
//
// - `types`: the declarations of @salsa/client, and of @salsa/elements, which reads the first's;
// - `tests`: @salsa/client's build, whose entry a module of the app imports.
//
// `just check` and `just test` run it, so that they work in a fresh checkout; with nothing to make
// it only looks at the files' times.
//
//   node web/scripts/needs.mjs types|tests

import { execFileSync } from 'node:child_process';
import { mkdirSync, readdirSync, renameSync, rmSync, statSync, utimesSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { emitDeclarations } from './declarations.mjs';

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** Whether `made` is missing or older than any of `sources`: files, or directories with all they
 * hold, themselves too (a file that went changes its directory's time). Unit tests don't count. */
export function outdated(made, sources) {
  const at = statSync(made, { throwIfNoEntry: false })?.mtimeMs;
  if (at === undefined) return true;
  const newer = (file) => {
    const s = statSync(file);
    if (s.isDirectory()) return s.mtimeMs > at || readdirSync(file).some((name) => newer(path.join(file, name)));
    return !file.endsWith('.test.ts') && s.mtimeMs > at;
  };
  return sources.some(newer);
}

/** The declarations of the package `which`, in its dist/types as build-package.mjs makes them. */
function declarations(which, alsoReads = []) {
  const root = path.join(web, 'packages', which);
  const types = path.join(root, 'dist', 'types');
  const reads = [path.join(root, 'src'), path.join(root, 'tsconfig.json'), ...alsoReads];
  const index = path.join(types, 'index.d.ts');
  if (!outdated(index, reads)) return index;
  // Beside dist/, then moved into it: a reader meanwhile finds the old ones or the new.
  const next = path.join(root, `.dist-${process.pid}`);
  const old = `${next}-old`;
  const began = new Date();
  const run = emitDeclarations(root, next, { stdio: 'inherit' });
  if (run.status !== 0) {
    rmSync(next, { recursive: true, force: true });
    process.exit(run.status ?? 1);
  }
  // A source saved while tsc ran is newer than what it made.
  utimesSync(path.join(next, 'index.d.ts'), began, began);
  mkdirSync(path.dirname(types), { recursive: true });
  if (statSync(types, { throwIfNoEntry: false })) renameSync(types, old);
  renameSync(next, types);
  rmSync(old, { recursive: true, force: true });
  console.log(`made ${path.relative(web, types)}/`);
  return index;
}

/** @salsa/client's dist/, by build-package.mjs. */
function clientBuild() {
  const root = path.join(web, 'packages', 'client');
  if (outdated(path.join(root, 'dist', 'salsa-client.js'), [path.join(root, 'src'), path.join(web, 'package-lock.json')])) {
    execFileSync(process.execPath, [path.join(web, 'scripts', 'build-package.mjs'), 'client'], { stdio: 'inherit' });
  }
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === import.meta.filename) {
  const what = process.argv[2];
  if (what !== 'types' && what !== 'tests') {
    console.error('usage: node web/scripts/needs.mjs types|tests');
    process.exit(2);
  }
  const crate = path.join(web, '..', 'crates', 'salsa-codecs');
  const glue = path.join(web, 'packages', 'client', 'src', 'display', 'codecs', 'salsa_codecs.d.ts');
  if (outdated(glue, [path.join(crate, 'src'), path.join(crate, 'Cargo.toml')])) await import('./codecs.mjs');
  if (what === 'types') declarations('elements', [declarations('client')]);
  else clientBuild();
}
