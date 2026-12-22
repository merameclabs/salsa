// The React example's build: its page and React, bundled into dist/, which the plain example's
// backend serves with `--page web/examples/react/dist`.
//
// @salsa/client and @salsa/elements are the two packages' builds in this repository
// (web/packages/*/dist, which `npm --prefix web run build` makes), imported by their names: until
// the packages are published, an application maps the names to the files so. The client's workers
// and WebAssembly aren't bundled: the elements load them from `assets`, which the backend serves
// at /vendor/client/.

import path from 'node:path';
import { defineConfig } from 'vite';

const packages = path.resolve(import.meta.dirname, '../../packages');

export default defineConfig({
  root: import.meta.dirname,
  resolve: {
    alias: {
      '@salsa/client': path.join(packages, 'client/dist/salsa-client.js'),
      '@salsa/elements': path.join(packages, 'elements/dist/salsa-elements.js'),
    },
  },
  oxc: {
    jsx: { runtime: 'automatic', importSource: 'react' },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    target: 'es2024',
  },
});
