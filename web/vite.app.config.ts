import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { defineConfig, type Plugin } from 'vite';

import { build as buildSettingsForm } from './app/src/admin/schema-form.ts';
import { toldByName } from './app/src/api-by-name.ts';
import { API_LEFT_OUT } from './app/src/api-left-out.ts';
import { ASSET_NAMES } from './packages/client/src/assets.ts';
import { apiMethodsLeftOut } from './scripts/api-methods.ts';
import { splitApp, staticModules } from './scripts/catalogue-split.ts';
import { catalogueAsTree } from './scripts/catalogue-tree.ts';
import { constTablesInlined } from './scripts/const-tables.ts';
import { argumentErrorsTerse } from './scripts/argument-errors.ts';
import { localExportNames } from './scripts/export-names.ts';
import { ghosttyWithoutEmbeddedWasm } from './scripts/ghostty-wasm.ts';
import { PRAGMA, PRAGMA_FRAG, preactH } from './scripts/preact-h.ts';
import { HELPER_ID, smallPreloadHelper } from './scripts/preload-helper.ts';
import { apiSchemasWithoutDescriptions } from './scripts/schema-descriptions.ts';
import { rootProperties, shadowStylesMinified } from './scripts/shadow-css.ts';
import { shortClassNames } from './scripts/short-classes.ts';
import { shortProps } from './scripts/short-props.ts';

// The web application: web/app/, built into web/dist/app/,
// which the edge serves at /app/ (index.html for every route, the rest under /app/assets/).
//
// - app/frame.html is the iframe page: its own entry, which the edge
//   serves at /embed/frame.
// - The CSP forbids inline scripts and styles, so nothing is inlined into index.html.
// - JSX is Vite's own Oxc transform, for Preact; there is no framework plugin. It is
//   the classic runtime's, Preact's `h(type, props, ...children)`, which each .tsx module imports
//   (scripts/preact-h.ts): no `children:` and list in each element, 1.09 kB of app_js_kb gzipped.
// - @salsa/client's six asset files keep their fixed names, so they go into a directory named by
//   their content's hash, `assets/client-HASH/` (HASH: the first 16 hex digits of SHA-256 over each
//   file's name, a NUL, its bytes and a NUL, in order), where `immutable` caching is safe. The
//   app's code gets the directory's path as the constant __SALSA_CLIENT_ASSETS__, which the
//   session view hands each element as `assets`: the client's own default (the directory of
//   salsa-client.js) is wrong once the client is bundled into the app's chunk.
// - @salsa/client is bundled from its sources (`@salsa/client` is packages/client/src/index.ts), as
//   the elements are, with ghostty-web as the package's own build bundles it (scripts/ghostty-wasm.ts);
//   its workers and WebAssembly are its dist/ files, above. From its sources the app's build can
//   leave out what only an embedder reads: the English of a session's errors (`ErrorDetail.message`;
//   `__SALSA_CLIENT_WORDS__: false`, packages/client/src/build.d.ts), which the app says in its own
//   words from the error's `code` and fields (workspace/failure.ts). 0.6 kB of app_js_kb, gzipped,
//   less the 0.1 kB its dist file's second minifying saved.
// - The messages of @salsa/client's and @salsa/elements' argument errors (a `TypeError` or a
//   `RangeError`: a property or an argument the library refuses, which the app's types never give
//   it) are left out (scripts/argument-errors.ts): 0.8 kB of app_js_kb, gzipped. The errors are still
//   thrown, where they were; `vite dev` and the packages' own builds keep their words. So are the
//   words of the settings form's refusals of a schema it can't draw, and of the client's refusals
//   of a ghostty-web whose internals moved (`CHECKS`; 0.3 kB).
// - @salsa/api's schema constants are bundled without their descriptions, which the app never
//   shows (scripts/schema-descriptions.ts), and its `Api` without the methods the app never calls
//   (app/src/api-left-out.ts, scripts/api-methods.ts).
// - The elements' English words (`AGENT_MESSAGES` and the lists') are left out:
//   `__SALSA_ELEMENTS_WORDS__: false` makes each default an empty object, which the minifier drops
//   with the tables only it used (1.6 kB of app_js_kb, gzipped; packages/elements/src/build.d.ts).
//   The app fills each with its own words as the module that shows the element loads (an element
//   draws as it is made, before any prop is set), and its `words()`/`messages()` return the whole
//   type, so tsc says when one is missing. The packages' own build keeps them, for an embedder.
// - `<salsa-confirmations>` is left out (1.0 kB of app_js_kb, gzipped): the app never shows it (its
//   inbox is confirms/), and `__SALSA_ELEMENTS_CONFIRMATIONS__: false` skips its `define`, so
//   nothing uses its class and the bundler drops it. The packages' own build defines the tag.
//   So is what only another host page uses (`__SALSA_ELEMENTS_HOST__: false`; 0.2 kB):
//   `PROPERTIES.tokens`, the table of the design tokens' names for a host page's code, which
//   neither page of the app reads, and the transfers of `<salsa-terminal>`'s `upload()` and
//   `download()`, in whose place the app uses `fileMoves`.
// - @salsa/elements is bundled from its sources (`@salsa/elements` is packages/elements/src/index.ts,
//   `@salsa/elements/lists` src/lists.ts), not from its dist/ files: salsa-elements.js is one
//   self-contained file for an embedder, with its own copy of the lists that salsa-lists.js has, and
//   the app, whose home loads the lists and whose sessions the main entry, would carry them twice.
//   From the sources each module is one, in one chunk.
//   The app's typecheck still reads the package's built types.
// - The message catalogue is bundled as a tree of its keys' parts, which it flattens back into the
//   same object as it loads (scripts/catalogue-tree.ts), and split: the entry's chunk keeps the
//   words its modules use, and the rest load with the lazily loaded views that use them
//   (scripts/catalogue-split.ts). A key named only as the literal a t() call takes is a number
//   there, in the call and in the catalogue, numbered as the modules name them, and most such
//   messages take their params by position (also catalogue-split.ts).
// - The elements' shadow roots' styles are minified, and the agent's and the lists' lose the
//   fallbacks of the design tokens the app's page always defines (scripts/shadow-css.ts), each call of `Api` names
//   no operation's id and its methods are made from one string, a line each, most of them named by a letter or two there
//   and at their calls (scripts/api-methods.ts; app/src/api-by-name.ts has the ones the app tells by name), and Vite's preload helper is a smaller one that
//   does what the app needs of it (scripts/preload-helper.ts).
// - Each export of a chunk that no chunk loads with import() (the design system's, the lists') is
//   named as the binding it exports, so `export{gs as $,…}` is `export{gs,…}`, and the design
//   system's go to the two chunks of views by position, as one list each takes apart (scripts/export-names.ts).
//   It changes the chunks after the bundler hashed their names, so each chunk it changed, and each
//   that names one, is named again by a hash of its final code: a name served as `immutable` is
//   never two contents.
// - A constant is written where it is read: the top level keeps `const` (`topLevelVar: false`; Vite
//   makes each a `var`, which the minifier leaves a variable), and a table of constants' members
//   are their values (scripts/const-tables.ts). The packages' builds do the same
//   (scripts/build-package.mjs): 0.3 kB of app_js_kb here, gzipped, and 1.0 there.
// - The props the app's JSX names most (`data-testid`, `class`, a component's `testId`…) are each
//   a letter (scripts/short-props.ts), and a hook on Preact that main.tsx sets first names them in
//   full again as each element is made (app/src/short-props.ts): 1.1 kB of app_js_kb, gzipped.
// - A class that the views name only in a literal `class="…"` is `_a`, `_b`… there and in the
//   style sheet (scripts/short-classes.ts): the same rules on the same elements, under shorter
//   names. One that anything else names (a string of the sources, a browser test, a tool, a check)
//   keeps its name: 0.9 kB of app_css_kb, gzipped, and 0.5 kB of app_js_kb.

// The design system's chunk (below), which the entry loads: the catalogue's split counts its
// modules as the entry's.
const DS_CHUNK = /\/app\/src\/(ds\/|when\.ts$)/;
const APP_SRC = path.join(import.meta.dirname, 'app', 'src');
const MAIN = path.join(APP_SRC, 'main.tsx');
const ENTRIES = [MAIN, path.join(APP_SRC, 'frame', 'main.ts')];
// The modules of the app that several lazily loaded views reach (a session's and the person's
// views', the admin's and the person's): in the design system's chunk too, with their words in
// en.ts, and so are the words several of those views say (catalogue-split.ts). As two chunks of
// their own (1.3 and 2.2 kB), with those words, they were 0.9 kB more of app_js_kb, gzipped, than
// in the entry's, for 2.7 kB more of it: a person who
// opens a session or a view of theirs loaded most of them anyway.
const SHARED = splitApp(APP_SRC, ENTRIES, (f) => DS_CHUNK.test(f), []).shared;
const IN_ENTRY = { test: (file: string) => DS_CHUNK.test(file) || SHARED.has(file) };
// The app's modules the entry imports statically, main.tsx itself too: the design system's chunk.
const ENTRY = staticModules(APP_SRC, [MAIN]);

const ELEMENTS_SRC = path.join(import.meta.dirname, 'packages', 'elements', 'src');
// @salsa/elements/lists and what it imports: the lists' chunk, which the entry and the client load.
const LISTS = staticModules(ELEMENTS_SRC, [path.join(ELEMENTS_SRC, 'lists.ts')]);
// How an agent's words are shown to who decides on them, which the entry's views and the agent's
// panel both use: in the lists' chunk too.
const CLIENT_SRC = path.join(import.meta.dirname, 'packages', 'client', 'src');
const SHOWN = path.join(CLIENT_SRC, 'shown.ts');
// @salsa/api, and the app's ticket source, which calls it: the API's chunk, which the entry and
// the iframe page load.
const API_SRC = path.join(import.meta.dirname, 'packages', 'api', 'src');
const TICKETS = path.join(APP_SRC, 'tickets.ts');
// What the workspace uses of the client at run time, which it loads beside the person's views' chunk.
const SESSION_CLIENT = path.join(APP_SRC, 'workspace', 'client.ts');
const CLIENT_DIST = path.join(import.meta.dirname, 'packages', 'client', 'dist');
/** The libraries' modules, bundled from their sources: @salsa/client's (with ghostty-web, which it
 * bundles), and @salsa/elements'. */
const LIBRARIES = (id: string): boolean =>
  id.startsWith(CLIENT_SRC + path.sep) || id.startsWith(ELEMENTS_SRC + path.sep) || id.includes(`${path.sep}node_modules${path.sep}ghostty-web${path.sep}`);
/** The modules whose every error refuses a constant of the build, which their tests check
 * (scripts/argument-errors.ts): the settings form's model, of @salsa/api's schema constant, and
 * the client's two shims of ghostty-web's internals, of the ghostty-web the lock file pins (each
 * says a member it reaches for `is gone`). */
const CHECKS: ReadonlySet<string> = new Set([
  path.join(APP_SRC, 'admin', 'schema-form.ts'),
  path.join(CLIENT_SRC, 'emulator.ts'),
  path.join(CLIENT_SRC, 'still.ts'),
]);
const CLIENT_ASSETS = Object.values(ASSET_NAMES);

function clientAssets(): { dir: string; files: Array<[string, Buffer]> } {
  const hash = createHash('sha256');
  const files: Array<[string, Buffer]> = [];
  for (const name of CLIENT_ASSETS) {
    const bytes = readFileSync(path.join(CLIENT_DIST, name));
    hash.update(name).update('\0').update(bytes).update('\0');
    files.push([name, bytes]);
  }
  return { dir: `client-${hash.digest('hex').slice(0, 16)}`, files };
}

/** Emits the client's assets into `assets/client-HASH/`, unchanged. */
function copyClientAssets(assets: ReturnType<typeof clientAssets>): Plugin {
  return {
    name: 'salsa-app-client-assets',
    generateBundle() {
      for (const [name, source] of assets.files) {
        this.emitFile({ type: 'asset', fileName: `assets/${assets.dir}/${name}`, source });
      }
    },
  };
}

/**
 * Fails a build in which the chunk named `from` would load the chunk named `not` before it runs
 * (by its imports, and theirs). Two such:
 * - the iframe page (frame.html) and the entry's chunk (the design system's, with the app's shell):
 *   what it loads is the client's and the lists', and a module of the
 *   lists the `lists` group missed would be pulled in there;
 * - the person's views (which home loads, and the workspace with them) and the client's chunk, which
 *   the shell loads beside them (views/chunk.tsx's `sessionClient`), and home's task box doesn't
 *   wait for: a module of theirs that imports @salsa/client or @salsa/elements would make it.
 */
function chunkWithout(from: string, not: string): Plugin {
  return {
    name: `salsa-app-${from}-without-${not}`,
    generateBundle(_options, bundle) {
      const chunks = new Map(Object.values(bundle).flatMap((c) => (c.type === 'chunk' ? [[c.fileName, c] as const] : [])));
      const start = [...chunks.values()].find((c) => c.name === from);
      if (start === undefined) this.error(`the build has no chunk named ${from} (web/vite.app.config.ts)`);
      const seen = new Set<string>();
      const todo = [start.fileName];
      while (todo.length > 0) {
        const file = todo.pop()!;
        if (seen.has(file)) continue;
        seen.add(file);
        const chunk = chunks.get(file);
        if (chunk?.name === not) this.error(`the chunk ${from} loads ${file}, which it mustn't (web/vite.app.config.ts)`);
        todo.push(...(chunk?.imports ?? []));
      }
    },
  };
}

const assets = clientAssets();

/** Where the edge serves the app. */
const BASE = '/app/';

export default defineConfig({
  root: path.join(import.meta.dirname, 'app'),
  base: BASE,
  plugins: [
    copyClientAssets(assets),
    // (Without the words of what it leaves out: only the app's own code calls it here.)
    ghosttyWithoutEmbeddedWasm({ words: false }),
    argumentErrorsTerse(LIBRARIES, (id) => CHECKS.has(id)),
    chunkWithout('frame', 'ds'),
    chunkWithout('person-views', 'salsa-client'),
    // (The settings' schema checked here by the form's own model: `__SALSA_SCHEMA_CHECKED__`.)
    apiSchemasWithoutDescriptions((settings) => void buildSettingsForm(settings, false)),
    // (Its methods named short where only calls say their names: the app's and the libraries' sources.)
    apiMethodsLeftOut(API_LEFT_OUT, { sources: [APP_SRC, CLIENT_SRC, ELEMENTS_SRC, API_SRC], named: toldByName }),
    // The agent's and the lists' styles, which only the app's page shows, without their fallbacks
    // of the design tokens that page always has (scripts/shadow-css.ts).
    shadowStylesMinified({ defined: rootProperties(readFileSync(path.join(APP_SRC, 'ds', 'tokens.css'), 'utf8')), only: ['ui.ts', 'agent.ts', 'targets.ts', 'recordings.ts'] }),
    // The classes the views name only in a literal `class="…"`, short there and in the style sheet
    // (scripts/short-classes.ts); one that a browser test, a tool or a check names keeps its name.
    shortClassNames({ app: APP_SRC, libraries: [CLIENT_SRC, ELEMENTS_SRC, API_SRC], named: [path.join(import.meta.dirname, 'tests'), path.join(import.meta.dirname, '..', 'tools'), path.join(import.meta.dirname, '..', 'checks')] }),
    shortProps(),
    preactH(),
    constTablesInlined(),
    localExportNames(),
    smallPreloadHelper(BASE),
    catalogueAsTree({
      srcDir: APP_SRC,
      entries: ENTRIES,
      entryAlso: IN_ENTRY,
    }),
  ],
  resolve: {
    alias: [
      { find: /^@salsa\/client$/, replacement: path.join(CLIENT_SRC, 'index.ts') },
      { find: /^@salsa\/elements$/, replacement: path.join(ELEMENTS_SRC, 'index.ts') },
      { find: /^@salsa\/elements\/lists$/, replacement: path.join(ELEMENTS_SRC, 'lists.ts') },
    ],
  },
  define: {
    __SALSA_CLIENT_ASSETS__: JSON.stringify(`/app/assets/${assets.dir}/`),
    __SALSA_ELEMENTS_WORDS__: 'false',
    __SALSA_ELEMENTS_CONFIRMATIONS__: 'false',
    __SALSA_ELEMENTS_HOST__: 'false',
    __SALSA_CLIENT_WORDS__: 'false',
    __SALSA_SCHEMA_CHECKED__: 'true',
  },
  oxc: {
    jsx: { runtime: 'classic', pragma: PRAGMA, pragmaFrag: PRAGMA_FRAG },
  },
  build: {
    outDir: path.join(import.meta.dirname, 'dist', 'app'),
    emptyOutDir: true,
    assetsDir: 'assets',
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    target: 'es2024',
    // The app's page, and the iframe page, which the edge serves at
    // /embed/frame: one element, driven by postMessage from a host page on a listed origin.
    rolldownOptions: {
      // A constant is written once, where it is defined: the bundler wrote an imported string (an
      // icon's path) wherever a `c ? a : b` read it, in each chunk (1.5 kB of app_js_kb, gzipped).
      // The minifier still writes a chunk's own short ones in place.
      optimization: { inlineConst: false },
      // The client's index only names its modules' exports: who imports `shown` from it (the held
      // acts' cards, on every page) loads that module, not the client.
      treeshake: { moduleSideEffects: [{ test: /\/packages\/client\/src\/index\.ts$/, sideEffects: false }] },
      input: {
        index: path.join(import.meta.dirname, 'app', 'index.html'),
        frame: path.join(import.meta.dirname, 'app', 'frame.html'),
      },
      // The design system (app/src/ds/) is one chunk, with what it needs (Preact, the messages):
      // the entry loads it anyway (the banner's menu, the buttons), and the views that are chunks
      // of their own share it. Without the group each component a few lazy views share was a
      // chunk of a few hundred bytes, and app_js_kb grew by 4.7 kB for the entry's 8.4 (53.bundle;
      // `just bundle-size` shows both). when.ts (a time as a person reads it),
      // which the entry and most lazy views import, is in it too, not a chunk of its own. So is
      // every module of the app that the entry imports statically: the entry's own chunk was a
      // second file that every page loads with this one, and one file of both is 0.18 kB less of
      // app_js_kb, gzipped. So is main.tsx itself, the
      // entry: as a chunk of its own it was 0.23 kB, and the names it imported from this one 0.1 kB
      // more. index.html then loads the lists' chunk
      // with a script of its own, before this one, which imports it: it runs once, first, as it
      // did as this chunk's import. The lists' modules are a group of theirs
      // (`lists`, first), so that this one's dependencies don't take them: the iframe page loads
      // them, and never this chunk (`chunkWithout('frame', 'ds')`).
      // @salsa/client (its modules, and ghostty-web's) and the modules of @salsa/elements that the
      // lists don't use (its main entry, the agent's) are one chunk: whoever loads the elements (the
      // workspace, a recording's player, the iframe page) loads the client, and as two chunks they
      // were 0.7 kB more of app_js_kb. Their dependencies aren't pulled in: the lists' modules
      // (src/lists.ts and what it imports) are the home's, in a chunk the entry loads, and one of
      // them in this group would have the entry load the client. A module of the elements not named
      // here gets a chunk of its own, which `just bundle-size` shows. This one holds what the workspace uses
      // of them at run time (workspace/client.ts), which the shell loads beside the person's views'
      // chunk, the workspace's, so that home's task box doesn't wait for it there.
      // @salsa/api and the app's ticket source (tickets.ts) are a group of theirs too, which the
      // entry and the iframe page at Guacamole's address load: that
      // page launches its connection through them, and never loads this chunk. It is the iframe
      // page's lazy chunk (frame/guacamole.ts), so the lists' group holds the preload helper,
      // which an `import()` loads first: in this chunk, the iframe page would load this chunk.
      output: {
        topLevelVar: false,
        codeSplitting: {
          groups: [
            { name: 'lists', test: (id: string) => LISTS.has(id) || id === SHOWN || id === HELPER_ID, priority: 1 },
            { name: 'api', test: (id: string) => id.startsWith(API_SRC + path.sep) || id === TICKETS, priority: 1 },
            { name: 'ds', test: (id: string) => IN_ENTRY.test(id) || ENTRY.has(id) },
            {
              name: 'salsa-client',
              test: (id: string) =>
                id === SESSION_CLIENT ||
                id.startsWith(CLIENT_SRC + path.sep) ||
                id.includes(`${path.sep}node_modules${path.sep}ghostty-web${path.sep}`) ||
                /\/packages\/elements\/src\/(index|agent|agent-model|markdown|files)\.ts$/.test(id),
              includeDependenciesRecursively: false,
            },
          ],
        },
      },
    },
  },
  worker: {
    format: 'es',
  },
});
