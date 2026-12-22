// @salsa/elements writes each shadow root's style as it reads, in a template literal handed to
// `replaceSync` (packages/elements/src: ui.ts, index.ts, agent.ts, targets.ts, recordings.ts), with
// its comments, its line breaks and its indents. No minifier touches a string's content, so the app
// carried all of it: about 0.6 kB of app_js_kb gzipped.
// The app's build writes each such style minified (lightningcss, which Vite already depends on), and
// so does the elements' own (build-package.mjs): 0.9 kB of 52.bundle's elements_js_kb.
// A style with a `${…}` or a backslash in it is left as it is written: its text is not the CSS. So is
// one whose minified text has one (lightningcss escapes a control character as `\1 `), which the
// template literal would read as its own escape.

import { transform } from 'lightningcss';
import path from 'node:path';
import type { Plugin } from 'vite';

const STYLE = /\.replaceSync\(`([^`]*)`\)/g;

/** `css` minified. Throws on CSS that lightningcss can't parse, with `where` in the message. */
export function minifyCss(css: string, where: string): string {
  try {
    const { code } = transform({ filename: where, code: Buffer.from(css), minify: true, errorRecovery: false });
    return code.toString();
  } catch (e) {
    throw new Error(`${where}: a shadow root's style isn't CSS lightningcss reads (web/scripts/shadow-css.ts): ${String(e)}`);
  }
}

/** Whether `text`, written between backticks, is a template literal whose value is `text`. */
function literal(text: string): boolean {
  return !/\$\{|[\\`]/.test(text);
}

/** `code` with each `.replaceSync(`…`)` style minified, and how many there were. */
export function withStylesMinified(code: string, where: string): { code: string; styles: number } {
  let styles = 0;
  const out = code.replace(STYLE, (call, css: string) => {
    if (!literal(css)) return call;
    const min = minifyCss(css, where);
    if (!literal(min)) return call;
    styles += 1;
    return `.replaceSync(\`${min}\`)`;
  });
  return { code: out, styles };
}

/** The Vite plugin: applies `withStylesMinified` to @salsa/elements' sources. A build that found no
 * style fails: the elements write them some other way now, and they'd be bundled whole again with
 * nothing said. */
export function shadowStylesMinified(): Plugin {
  const dir = `${path.sep}packages${path.sep}elements${path.sep}src${path.sep}`;
  let styles = 0;
  return {
    name: 'salsa-shadow-styles-minified',
    enforce: 'pre',
    buildStart() {
      styles = 0;
    },
    transform(code, id) {
      const file = id.split('?')[0]!;
      if (!file.includes(dir) || !file.endsWith('.ts')) return null;
      const out = withStylesMinified(code, path.relative(process.cwd(), file));
      if (out.styles === 0) return null;
      styles += out.styles;
      return { code: out.code, map: null };
    },
    generateBundle() {
      if (styles === 0) this.error("the build minified no shadow root's style: how do @salsa/elements write them now? (web/scripts/shadow-css.ts)");
    },
  };
}
