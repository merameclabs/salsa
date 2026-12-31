// Builds a client package's `dist/`: each entry a
// self-contained ES module under a fixed name (but for a package it imports by name, as said here),
// its WebAssembly copied beside them, and tsc's declarations of its public entry under `dist/types/`.
//
//   node web/scripts/build-package.mjs client|elements|api|sdk
//
// - **@salsa/client:** `salsa-client.js` (the public entry, with ghostty-web and fzstd bundled),
//   `net-worker.js`, `display-worker.js`, `codec-worker.js` and `audio-worklet.js` (a worker gets
//   no import map, so each is whole), `ghostty-vt.wasm` and `salsa_codecs_bg.wasm`.
// - **@salsa/elements:** `salsa-elements.js`, all seven elements, which imports `@salsa/client` by
//   that name and nothing else, so a host serves it alone;
//   and `salsa-lists.js` (`@salsa/elements/lists`), the
//   three list elements alone (not the agent), which imports nothing. Each has its own copy of the
//   lists. Salsa's app, whose home loads the lists and whose sessions the main entry, bundles the
//   package's sources (web/vite.app.config.ts), so it carries them once.
// - **@salsa/api:** `salsa-api.js`, the client and its generated `Api`, for a host's backend (Node)
//   or page. It imports nothing. Salsa's own app, scripts and tests import the package's sources
//   (its workspace `exports`); the tarball's manifest names this file (its `publishConfig.exports`,
//   pack-packages.mjs).
// - **@salsa/sdk:** `salsa-sdk.js`, the SDK for an agent's own code on Node, which imports
//   `@salsa/api` by that name (its tarball depends on it) and Node's own modules (`node:…`), and
//   nothing else.
//
// @salsa/elements' shadow roots' styles are written minified, as the app's build writes them
// (shadow-css.ts): 0.9 kB of 52.bundle's elements_js_kb. And side by side, in variables at each
// file's top, where gzip packs each with the others: 0.5 kB more.
//
// Assets keep fixed names: a host serves them from its own origin under the `assets` base it
// gives the sessions. Nothing is inlined, and nothing is emitted that the sessions don't load:
// ghostty-web's base64 copy of its WebAssembly is left out (ghostty-wasm.ts).
//
// A constant is written where it is read. The minifier does that for a top-level `const` and not
// for a `var`, which Vite makes of each one unless told not to (`topLevelVar`, for engines that
// are slow to check a `const` is set): so @salsa/client, whose protocol is numbers by name, keeps
// `const` (`KEEPS_CONST`), and `RECORD_HEADER` is `8` at each read. The others don't: the
// elements' two files were 0.11 kB larger with it, of a budget with none to give (52.bundle's
// elements_js_kb). A table of constants' members go the same way, in every package
// (const-tables.ts). Both together are 1.0 kB of app_js_kb,
// gzipped, which bundles `salsa-client.js` (its top level is `var` again there, its constants
// already written out).

import { copyFileSync, existsSync, mkdirSync, renameSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';
import { constTablesInlined } from './const-tables.ts';
import { emitDeclarations } from './declarations.mjs';
import { ghosttyWithoutEmbeddedWasm } from './ghostty-wasm.ts';
import { shadowStylesMinified } from './shadow-css.ts';

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** Each package's entries, in the order they are built: [the entry under src/, its file in dist/,
 * `bundle`'s options]. `just bundle-size` builds one again in memory (`bundle`, `write: false`) to
 * say which sources a dist file carries. */
export const ENTRIES = {
  client: [
    ['index.ts', 'salsa-client.js', { exports: true }],
    ['net/worker.ts', 'net-worker.js', {}],
    ['display/worker.ts', 'display-worker.js', {}],
    ['display/codec-worker.ts', 'codec-worker.js', {}],
    ['audio/worklet.ts', 'audio-worklet.js', {}],
  ],
  elements: [
    ['index.ts', 'salsa-elements.js', { exports: true, external: ['@salsa/client'] }],
    // Of the client, it uses only `shown`, which is in it: it stays without the sessions.
    ['lists.ts', 'salsa-lists.js', { exports: true, alias: { '@salsa/client': path.join(web, 'packages', 'client', 'src', 'shown.ts') } }],
  ],
  api: [['index.ts', 'salsa-api.js', { exports: true }]],
  sdk: [['index.ts', 'salsa-sdk.js', { exports: true, external: ['@salsa/api', /^node:/] }]],
};

/** The packages whose builds keep a top-level `const` (the top of this file says why). */
const KEEPS_CONST = new Set(['client']);

/** wasm-bindgen's glue names its module by `new URL(…, import.meta.url)`, for a default init
 * that the sessions never use (they post a compiled module, `initSync`). Without this, the
 * bundler would emit a second copy of the module under a hashed name. */
const glueDefaultUrl = {
  name: 'salsa-codecs-glue-default-url',
  enforce: 'pre',
  transform(code, id) {
    if (!id.includes(`${path.sep}codecs${path.sep}salsa_codecs.js`)) return null;
    return code.replace("new URL('salsa_codecs_bg.wasm', import.meta.url)", "new URL('salsa_codecs_bg.wasm', self.location.href)");
  },
};

/** ghostty-web's "not initialized" error quotes example code (`import { init, Terminal } from
 * "ghostty-web"`) in a string, which reads as a bare import to anything that scans the bundle for
 * one (the packages' dist check, a host's own tooling). The sessions never throw it (they hand
 * each terminal its own Ghostty instance); the example's specifier loses its quotes. */
const ghosttyExample = {
  name: 'salsa-ghostty-error-example',
  enforce: 'pre',
  transform(code, id) {
    if (!id.includes(`${path.sep}ghostty-web${path.sep}dist${path.sep}`)) return null;
    return code.replaceAll('from "ghostty-web";', 'from ghostty-web;');
  },
};

/** One ES module of the package `which`: `entry` (under src/) as `file`, self-contained but for
 * `external` (bare names left as they are) and `alias` (bare names taken from another module),
 * written into `outDir` (the package's dist/). With
 * `write: false` nothing is written, and Vite's answer (the bundle, with each module's rendered
 * code) is returned. */
export async function bundle(which, entry, file, { external = [], exports = false, alias = {} } = {}, { write = true, outDir } = {}) {
  const root = path.join(web, 'packages', which);
  return await build({
    configFile: false,
    root,
    logLevel: write ? 'warn' : 'silent',
    publicDir: false,
    resolve: { alias },
    plugins: [glueDefaultUrl, ghosttyExample, ghosttyWithoutEmbeddedWasm(), constTablesInlined(), ...(which === 'elements' ? [shadowStylesMinified(null, { together: true })] : [])],
    worker: { format: 'es' },
    build: {
      write,
      outDir: outDir ?? path.join(root, 'dist'),
      emptyOutDir: false,
      target: 'es2024',
      assetsInlineLimit: 0,
      modulePreload: false,
      copyPublicDir: false,
      reportCompressedSize: false,
      rollupOptions: {
        input: { [file]: path.join(root, 'src', entry) },
        external,
        preserveEntrySignatures: exports ? 'strict' : false,
        output: {
          format: 'es',
          entryFileNames: file,
          codeSplitting: false,
          topLevelVar: !KEEPS_CONST.has(which),
          assetFileNames: '[name][extname]',
        },
      },
    },
  });
}

/** The package `which`'s files, built into `out`. Throws what is wrong: with `status` (the exit
 * code), a failure it names; without, the bundler's. */
async function buildInto(which, root, out) {
  for (const [entry, file, options] of ENTRIES[which]) await bundle(which, entry, file, options, { outDir: out });
  if (which === 'client') {
    copyFileSync(path.join(web, 'node_modules', 'ghostty-web', 'ghostty-vt.wasm'), path.join(out, 'ghostty-vt.wasm'));
    copyFileSync(path.join(root, 'src', 'display', 'codecs', 'salsa_codecs_bg.wasm'), path.join(out, 'salsa_codecs_bg.wasm'));
  }
  // tsc's declarations of the package's sources, `@internal` members stripped, under dist/types.
  const run = emitDeclarations(root, path.join(out, 'types'), { stdio: 'inherit' });
  if (run.status !== 0) throw Object.assign(new Error('tsc failed, above'), { status: run.status ?? 1 });
}

async function main(which) {
  if (ENTRIES[which] === undefined) {
    console.error('usage: node web/scripts/build-package.mjs client|elements|api|sdk');
    process.exit(2);
  }
  const root = path.join(web, 'packages', which);
  const dist = path.join(root, 'dist');
  // Built beside dist/ (.dist-PID, git-ignored), which then takes its place in two renames: a page
  // of the example hosts (web/examples/plain/serve.py serves dist/) or a build reading it meanwhile
  // (`just bundle-size` beside a `just e2e`) finds the old files or the new, never an empty
  // directory for the length of the build.
  const next = path.join(root, `.dist-${process.pid}`);
  const old = `${next}-old`;
  rmSync(next, { recursive: true, force: true });
  mkdirSync(next, { recursive: true });
  try {
    await buildInto(which, root, next);
  } catch (e) {
    rmSync(next, { recursive: true, force: true });
    console.error(e?.status ? e.message : (e?.stack ?? String(e)));
    process.exit(e?.status ?? 1);
  }
  if (existsSync(dist)) renameSync(dist, old);
  renameSync(next, dist);
  rmSync(old, { recursive: true, force: true });
  console.log(`built ${path.relative(web, dist)}/`);
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === import.meta.filename) await main(process.argv[2]);
