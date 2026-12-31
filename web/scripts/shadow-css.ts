// @salsa/elements writes each shadow root's style as it reads, in a template literal handed to
// `replaceSync` (packages/elements/src: ui.ts, index.ts, agent.ts, targets.ts, recordings.ts), with
// its comments, its line breaks and its indents. No minifier touches a string's content, so the app
// carried all of it: about 0.6 kB of app_js_kb gzipped.
// The app's build writes each such style minified (lightningcss, which Vite already depends on), and
// so does the elements' own (build-package.mjs): 0.9 kB of 52.bundle's elements_js_kb.
// A style with a `${…}` or a backslash in it is left as it is written: its text is not the CSS. So is
// one whose minified text has one (lightningcss escapes a control character as `\1 `), which the
// template literal would read as its own escape.
//
// The packages' build then writes each file's styles side by side at its top (`withStylesTogether`):
// they are far more like one another than like the code around each, and the agent's was out of
// gzip's reach of the lists'. 0.5 kB more of elements_js_kb.

//
// A style of an element that only the app's own page shows (the agent's, the lists': ui.ts,
// agent.ts, targets.ts, recordings.ts) also loses each fallback of a property that page defines:
// `var(--salsa-space-4, 1rem)` is `var(--salsa-space-4)` where the app's design tokens
// (app/src/ds/tokens.css) give `--salsa-space-4` on `:root`, in either theme, so the fallback is
// what an embedder's page without the tokens gets and the app's never does. 0.2 kB of app_js_kb,
// gzipped. The iframe page, which a host page themes, shows none of those elements, and the
// session elements' style (index.ts) keeps every fallback.

import { transform } from 'lightningcss';
import path from 'node:path';
import { parseSync, type Plugin } from 'vite';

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

/** The custom properties `css` declares in a rule whose selectors include `:root`: what every
 * element of a page with that style sheet inherits, whatever its theme. `css` is flat rules. */
export function rootProperties(css: string): Set<string> {
  const found = new Set<string>();
  for (const [, selectors, body] of css.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!selectors!.split(',').some((selector) => selector.trim() === ':root')) continue;
    for (const [, name] of body!.matchAll(/(--[a-z0-9-]+)\s*:/g)) found.add(name!);
  }
  return found;
}

/** `css` with each `var(--name, fallback)` whose `--name` is in `defined` written `var(--name)`:
 * the fallback (another `var()`, perhaps) is never used where the property is always defined. */
export function withoutFallbacks(css: string, defined: ReadonlySet<string>): string {
  let out = '';
  let at = 0;
  for (;;) {
    const start = css.indexOf('var(', at);
    if (start < 0) return out + css.slice(at);
    // To the call's own closing parenthesis, and its first comma outside any inner call.
    let end = start + 4;
    let comma = -1;
    for (let depth = 1; depth > 0 && end < css.length; end++) {
      const c = css[end];
      if (c === '(') depth += 1;
      else if (c === ')') depth -= 1;
      else if (c === ',' && depth === 1 && comma < 0) comma = end;
    }
    const name = css.slice(start + 4, comma < 0 ? end - 1 : comma).trim();
    if (comma >= 0 && defined.has(name)) {
      out += `${css.slice(at, start)}var(${name})`;
      at = end;
    } else {
      // Left as it is; a `var()` inside its fallback is read in its turn.
      out += css.slice(at, start + 4);
      at = start + 4;
    }
  }
}

/** `code` with each `.replaceSync(`…`)` style minified, and how many there were; with `defined`,
 * each without its fallbacks of those properties first. */
export function withStylesMinified(code: string, where: string, defined: ReadonlySet<string> | null = null): { code: string; styles: number } {
  let styles = 0;
  const out = code.replace(STYLE, (call, written: string) => {
    if (!literal(written)) return call;
    const css = defined === null ? written : withoutFallbacks(written, defined);
    const min = minifyCss(css, where);
    if (!literal(min)) return call;
    styles += 1;
    return `.replaceSync(\`${min}\`)`;
  });
  return { code: out, styles };
}

/** `code` (a chunk as it is written, minified) with each `.replaceSync(`…`)` style's text in a
 * variable of the chunk's top, after its imports, one after the other, and the call reading its
 * variable; and how many there were. The texts are alike (the same properties, the same tokens with
 * the same fallbacks) and nothing like the code between them: side by side, each is within gzip's
 * reach of the others, and packed with the tables their text makes, not the code's. A style with a
 * `${…}` or a backslash stays where it is, as when minified. The variables are `_0`, `_1`…, or
 * with the first of a few such prefixes that the chunk has before no digit, so they are no names
 * of its own. */
export function withStylesTogether(code: string, where: string): { code: string; styles: number } {
  const prefix = ['_', '$', '_$', '$_', '__'].find((p) => !new RegExp(`${p.replaceAll('$', '\\$')}\\d`).test(code));
  if (prefix === undefined) throw new Error(`${where} has every name the build would give a style (web/scripts/shadow-css.ts)`);
  const texts: string[] = [];
  const out = code.replace(STYLE, (call, written: string) => {
    if (!literal(written)) return call;
    texts.push(written);
    return `.replaceSync(${prefix}${texts.length - 1})`;
  });
  if (texts.length === 0) return { code, styles: 0 };
  const parsed = parseSync(where, out);
  if (parsed.errors.length > 0) throw new Error(`${where} doesn't parse: ${parsed.errors[0]!.message} (web/scripts/shadow-css.ts)`);
  // After the last import: the chunk's imports stay its first words.
  const at = Math.max(0, ...parsed.program.body.filter((node) => node.type === 'ImportDeclaration').map((node) => node.end));
  const vars = `var ${texts.map((text, i) => `${prefix}${i}=\`${text}\``).join(',')};`;
  return { code: out.slice(0, at) + vars + out.slice(at), styles: texts.length };
}

/** The Vite plugin: applies `withStylesMinified` to @salsa/elements' sources; with `page`, to the
 * modules it names (`only`, by file name) without their fallbacks of the properties the page
 * defines. A build that found no
 * style fails: the elements write them some other way now, and they'd be bundled whole again with
 * nothing said. */
export function shadowStylesMinified(page: { readonly defined: ReadonlySet<string>; readonly only: readonly string[] } | null = null, { together = false } = {}): Plugin {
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
      // `page`: the properties a page defines, for the modules of the elements only it shows.
      const defined = page !== null && page.only.includes(path.basename(file)) ? page.defined : null;
      const out = withStylesMinified(code, path.relative(process.cwd(), file), defined);
      if (out.styles === 0) return null;
      styles += out.styles;
      return { code: out.code, map: null };
    },
    // `together` (the packages' build): each chunk's styles side by side at its top
    // (`withStylesTogether`), once it is minified: the minifier would write a variable read once
    // where it is read again.
    generateBundle(_options, bundle) {
      if (styles === 0) this.error("the build minified no shadow root's style: how do @salsa/elements write them now? (web/scripts/shadow-css.ts)");
      if (!together) return;
      for (const chunk of Object.values(bundle)) {
        if (chunk.type !== 'chunk') continue;
        if (chunk.map) this.error(`${chunk.fileName} has a source map, which moving its styles would leave wrong (web/scripts/shadow-css.ts)`);
        try {
          chunk.code = withStylesTogether(chunk.code, chunk.fileName).code;
        } catch (e) {
          this.error((e as Error).message);
        }
      }
    },
  };
}
