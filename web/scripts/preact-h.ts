// The app's JSX as Preact's `h(type, props, ...children)`.
//
// The automatic runtime (`jsx: react-jsx`, `jsxImportSource: preact`) writes each element as
// `jsx(type, {...props, children: [a, b]})`: a `children:` and a list in every element with children,
// about 1,400 of them in the app. The classic one writes `h(type, props, a, b)`, Preact's own
// `createElement`, which makes the same vnode (the key and the ref taken out of the props, one child
// as itself, several as a list): 1.09 kB less of app_js_kb, gzipped, and Preact's jsx-runtime module
// goes. The app's build (vite.app.config.ts) and its dev server only: the typecheck reads tsconfig's
// automatic runtime, whose types are the same.
//
// The classic runtime calls a name in scope, which no source has to import: this plugin adds the
// import to each `.tsx` module of the app, as names no source uses (`__h`, `__F`), at the module's
// end (an import is hoisted wherever it is), so nothing before it moves and the source map stays.
// A module that names either itself fails the build.

import type { Plugin } from 'vite';

export const PRAGMA = '__h';
export const PRAGMA_FRAG = '__F';

const IMPORT = `\nimport { h as ${PRAGMA}, Fragment as ${PRAGMA_FRAG} } from 'preact';\n`;
const NAMED = new RegExp(`(?<![\\w$])(${PRAGMA}|${PRAGMA_FRAG})(?![\\w$])`);

/** `code` (a `.tsx` module's source, `file`) with the import of Preact's `h` and `Fragment` as the
 * classic runtime's names. Throws when the source names either already. */
export function withPreactH(file: string, code: string): string {
  const named = NAMED.exec(code);
  if (named !== null) throw new Error(`${file} names ${named[1]}, the name the app's build gives Preact's ${named[1] === PRAGMA ? 'h' : 'Fragment'} (web/scripts/preact-h.ts)`);
  return code + IMPORT;
}

/** The Vite plugin: each `.tsx` module outside node_modules imports `h` and `Fragment`, before the
 * JSX transform (Vite's `oxc.jsx`: `runtime: 'classic'`, `pragma: PRAGMA`, `pragmaFrag: PRAGMA_FRAG`). */
export function preactH(): Plugin {
  return {
    name: 'salsa-app-preact-h',
    enforce: 'pre',
    transform(code, id) {
      const file = id.split('?')[0]!;
      if (!file.endsWith('.tsx') || file.includes('/node_modules/')) return null;
      try {
        return { code: withPreactH(file, code), map: null };
      } catch (e) {
        this.error((e as Error).message);
      }
    },
  };
}
