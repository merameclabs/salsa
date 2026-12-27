// Vite wraps each lazy `import()` of the app's in its preload helper (`\0vite/preload-helper.js`,
// `__vitePreload(load, deps)`), which links the chunk's own imports and CSS as it loads it, so they
// download side by side rather than one after another. Vite's helper also reads a CSP nonce from a
// `<meta property=csp-nonce>`, tells `modulepreload` from `preload` in browsers that lack the first,
// resolves each file through `import.meta.resolve` for a relative base, and fires a
// `vite:preloadError` event on a failure. The app needs none of that: Salsa's CSP has no nonce, its
// browsers all have `modulepreload` (target es2024), its base is `/app/`, and nothing listens for the
// event (a failure rejects the `import()` either way, which the lazy views show). Its helper was
// 1.2 kB of the entry's chunk gzipped, this one 0.8 kB less.
//
// What it keeps: each file is linked once, and not at all when the page already links it (the
// entry's own chunks and stylesheet, in index.html); a stylesheet is waited for before the chunk
// runs, by every `import()` that needs it while it loads, so a lazy view never draws unstyled. One
// that fails to load fails the `import()`, and is linked again when the `import()` is tried again.
//
// Since Vite 8.4 an `import().then(use)` whose `use` is written in place is wrapped in a second
// export, `__vitePreloadThunk`: the load answers a function of what `use` does, which the helper
// calls once the chunk and its files are in. Vite's own is the one line this one has too.

import type { Plugin } from 'vite';

/** Vite's id for its helper's module. */
export const HELPER_ID = '\0vite/preload-helper.js';

/** The helper's module for an app served under `base` (`/app/`). */
export function preloadHelper(base: string): string {
  return `const seen = new Map();
const link = (href, css) => {
  if ([...document.getElementsByTagName('link')].some((l) => l.href === href)) return;
  const l = document.createElement('link');
  l.rel = css ? 'stylesheet' : 'modulepreload';
  l.crossOrigin = '';
  l.href = href;
  document.head.append(l);
  if (css) return new Promise((loaded, failed) => {
    l.onload = loaded;
    l.onerror = () => {
      seen.delete(href);
      l.remove();
      failed(new Error('Unable to preload CSS for ' + href));
    };
  });
};
export const __vitePreload = (load, deps) =>
  Promise.all((deps ?? []).map((dep) => {
    const href = new URL(${JSON.stringify(base)} + dep, location.href).href;
    if (!seen.has(href)) seen.set(href, link(href, dep.endsWith('.css')));
    return seen.get(href);
  })).then(load);
export const __vitePreloadThunk = (load, deps) => __vitePreload(load, deps).then((run) => run?.());
`;
}

/** The Vite plugin: writes Vite's helper as `preloadHelper(base)`. A build that loaded no helper
 * fails: the app's lazy views would then load some other way, which must be looked at. */
export function smallPreloadHelper(base: string): Plugin {
  let applied = false;
  return {
    name: 'salsa-small-preload-helper',
    enforce: 'pre',
    buildStart() {
      applied = false;
    },
    transform(_code, id) {
      if (id !== HELPER_ID) return null;
      applied = true;
      return { code: preloadHelper(base), map: null };
    },
    generateBundle() {
      if (!applied) this.error("the build wrote no Vite preload helper: how do the app's lazy views load now? (web/scripts/preload-helper.ts)");
    },
  };
}
