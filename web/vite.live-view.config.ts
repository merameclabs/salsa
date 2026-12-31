import { readFileSync } from 'node:fs';

import { defineConfig, type Plugin } from 'vite';

// The MCP Apps live view: one HTML document, its script inlined in one
// `<script type="module">` and its styles in `<style>`, referencing no URL. A host renders it in
// a sandboxed iframe whose CSP allows inline script and style but no other origin's, no worker and
// no WebAssembly. Built into web/dist/mcp-app/, which the edge never serves as a
// page: /mcp's resources/read reads it.
//
// Vite writes the entry's chunk apart; `inline` puts it into the HTML and drops the chunk.
function inline(): Plugin {
  return {
    name: 'salsa-live-view-inline',
    enforce: 'post',
    generateBundle(_options, bundle) {
      const html = Object.values(bundle).find((f) => f.type === 'asset' && f.fileName.endsWith('.html'));
      if (html === undefined || html.type !== 'asset') throw new Error('no live-view.html in the bundle');
      let text = String(html.source);
      for (const [name, file] of Object.entries(bundle)) {
        if (file.type === 'chunk') {
          const tag = new RegExp(`<script type="module"[^>]*src="[^"]*${escape(file.fileName)}"[^>]*></script>`);
          if (!tag.test(text)) throw new Error(`live-view.html doesn't load ${file.fileName}`);
          // `</script` inside the code would end the element early.
          const code = file.code.replace(/<\/script/gi, '<\\/script');
          text = text.replace(tag, () => `<script type="module">${code}</script>`);
          delete bundle[name];
        } else if (file.type === 'asset' && file.fileName.endsWith('.css')) {
          const tag = new RegExp(`<link rel="stylesheet"[^>]*href="[^"]*${escape(file.fileName)}"[^>]*>`);
          text = text.replace(tag, () => `<style>${String(file.source)}</style>`);
          delete bundle[name];
        }
      }
      html.source = text;
    },
  };
}

function escape(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** The version the view tells its host (`appInfo.version`): the client's, which it is built from. */
const version = (JSON.parse(readFileSync(new URL('./packages/client/package.json', import.meta.url), 'utf8')) as { version: string }).version;

export default defineConfig({
  base: './',
  define: { __SALSA_VERSION__: JSON.stringify(version) },
  plugins: [inline()],
  build: {
    outDir: 'dist/mcp-app',
    emptyOutDir: true,
    assetsInlineLimit: Number.MAX_SAFE_INTEGER,
    cssCodeSplit: false,
    modulePreload: false,
    target: 'es2024',
    rollupOptions: {
      input: 'live-view.html',
    },
  },
});
