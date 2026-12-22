// The packages' API reports: tsc's declarations of a
// package's public entry (`src/index.ts`) and of every module they reach, rolled up into one file
// that is committed, so that a change to the public surface shows in review.
//
//   node web/scripts/api-report.mjs write|check PACKAGE_DIR
//
// 1. tsc emits the package's declarations into a scratch directory, `@internal` members stripped.
// 2. From `index.d.ts` it follows every relative specifier of an `import … from` or `export … from`
//    declaration, depth-first in the order they appear, each file once (`./x.ts` is `x.d.ts`).
// 3. The report is a header line, then for each file in that order a blank line, `// src/PATH.d.ts`
//    and the file's text unchanged.
// 4. `write` writes PACKAGE_DIR/api/NAME.api.d.ts (NAME: the package directory's name); `check`
//    writes nothing and exits 1, with a unified diff, when the committed report differs. Neither
//    reads the committed report to make the new one.

import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { emitDeclarations, reachedDeclarations } from './declarations.mjs';

function fail(message) {
  console.error(`api-report: ${message}`);
  process.exit(2);
}

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const [mode, dir] = process.argv.slice(2);
if ((mode !== 'write' && mode !== 'check') || dir === undefined) {
  fail('usage: node web/scripts/api-report.mjs write|check PACKAGE_DIR');
}
const pkgDir = path.resolve(dir);
const pkg = JSON.parse(readFileSync(path.join(pkgDir, 'package.json'), 'utf8'));
const reportPath = path.join(pkgDir, 'api', `${path.basename(pkgDir)}.api.d.ts`);

/** tsc's declarations of the package at `dir`, into `out` (a new scratch directory by default):
 * its path. `project`: the tsconfig tsc runs (the package's own by default). */
function emit(dir, out = mkdtempSync(path.join(tmpdir(), 'salsa-api-')), project = dir) {
  const run = emitDeclarations(dir, out, { encoding: 'utf8' }, project);
  if (run.status !== 0) {
    rmSync(out, { recursive: true, force: true });
    fail(`tsc failed:\n${run.stdout}${run.stderr}`);
  }
  return out;
}

/** tsc's declarations of the package, into a scratch directory: its path. A package of the
 * workspace that it depends on (@salsa/elements on @salsa/client) is read as tsc declares it from
 * its sources in this tree, not from its build's dist/types, which may be older than they are:
 * the report is of the tree, with or without a build (tools/checks/line --plan runs it with none). */
function declarations() {
  const packages = path.join(web, 'packages');
  const deps = Object.keys(pkg.dependencies ?? {}).flatMap((name) => {
    const dir = path.join(packages, name.replace(/^@salsa\//, ''));
    return name.startsWith('@salsa/') && existsSync(path.join(dir, 'src', 'index.ts')) ? [[name, dir]] : [];
  });
  if (deps.length === 0) return emit(pkgDir);
  // A tsconfig of the package's with each dependency's `paths` at its declarations. It is under
  // web/node_modules, so that tsc finds the `types` the package names as it does from the package.
  const cache = path.join(web, 'node_modules', '.cache');
  mkdirSync(cache, { recursive: true });
  const scratch = mkdtempSync(path.join(cache, 'salsa-api-'));
  process.on('exit', () => rmSync(scratch, { recursive: true, force: true })); // fail() exits, past any finally
  const paths = {};
  for (const [name, dir] of deps) paths[name] = [path.join(emit(dir, path.join(scratch, name)), 'index.d.ts')];
  const project = path.join(scratch, 'tsconfig.json');
  writeFileSync(project, JSON.stringify({ extends: path.join(pkgDir, 'tsconfig.json'), compilerOptions: { paths },
    include: [path.join(pkgDir, 'src')] }));
  return emit(pkgDir, undefined, project);
}

function report(out) {
  let visited;
  try {
    visited = reachedDeclarations(out, ['index.d.ts']);
  } catch (e) {
    fail(e.message);
  }
  let result = `// The public API of ${pkg.name} ${pkg.version}: tsc's declarations of src/index.ts and every module they reach.\n`;
  for (const [file, text] of visited) result += `\n// src/${file}\n${text}`;
  return result;
}

const out = declarations();
let text;
try {
  text = report(out);
} finally {
  rmSync(out, { recursive: true, force: true });
}

if (mode === 'write') {
  mkdirSync(path.dirname(reportPath), { recursive: true });
  writeFileSync(reportPath, text);
  console.log(`wrote ${path.relative(process.cwd(), reportPath)}`);
  process.exit(0);
}
const committed = existsSync(reportPath) ? readFileSync(reportPath, 'utf8') : null;
if (committed === text) {
  console.log(`${path.relative(process.cwd(), reportPath)} is current`);
  process.exit(0);
}
// A unified diff of the committed report against the new one.
const scratch = mkdtempSync(path.join(tmpdir(), 'salsa-api-check-'));
try {
  const fresh = path.join(scratch, path.basename(reportPath));
  writeFileSync(fresh, text);
  const diff = spawnSync('diff', ['-u', committed === null ? '/dev/null' : reportPath, fresh], { encoding: 'utf8' });
  console.error(`${path.relative(process.cwd(), reportPath)} isn't current (node web/scripts/api-report.mjs write ${dir}):`);
  console.error(diff.stdout || diff.stderr || '(no diff tool)');
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
process.exit(1);
