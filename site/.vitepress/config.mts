// Salsa's documentation site: the markdown under docs/, as it is, built by VitePress and published
// with GitHub Pages (.github/workflows/docs.yml).
//
//   npm --prefix site ci && npm --prefix site run build     the site, into site/.vitepress/dist
//   npm --prefix site run dev                               the site as you edit, on localhost:5173
//
// The docs stay where they are and as they are written, for reading in the repository:
// - A link to a file outside the pages (source, a report's JSON, the README) leads to it on
//   GitHub; one to a file the repository doesn't hold fails the build (repo-links.ts).
// - Headings get the anchors GitHub gives them, so `page.md#a-heading` works in both places, and
//   a link to an anchor its page doesn't have fails the build too.
//
// DOCS_BASE is the path the site is served under (`/salsa/` on GitHub Pages, which the workflow
// passes from actions/configure-pages); DOCS_BRANCH the branch its GitHub links name.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import type MarkdownIt from 'markdown-it';
import { defineConfig } from 'vitepress';

import { repoLinks } from './repo-links.ts';

const ROOT = fileURLToPath(new URL('../../', import.meta.url));
const DOCS = path.join(ROOT, 'docs');
const GITHUB = 'https://github.com/merameclabs/salsa';
const BRANCH = process.env['DOCS_BRANCH'] || 'main';

let base = process.env['DOCS_BASE'] || '/salsa/';
if (!base.startsWith('/')) base = `/${base}`;
if (!base.endsWith('/')) base = `${base}/`;

/** What under docs/ is a page: all of it but a report's own directory, which holds its data. */
const isPage = (fromDocs: string): boolean => !/^reports\/[^/]+\//.test(fromDocs);

/** Pages with no heading of their own to take a title from. `salsa agent-guide` prints
 * docs/agent-guide.md byte for byte, so its title is set here and not in the file. */
const TITLES: Record<string, string> = { 'agent-guide.md': 'For an AI agent' };

/** A heading's anchor as GitHub makes it: lowercase, punctuation dropped, each space a dash. So a
 * link written for the repository (`operator.md#salsa-in-a-container`) finds its heading here. */
function githubSlug(heading: string): string {
  return heading
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc}\- ]/gu, '')
    .replace(/ /g, '-');
}

// The app's own icon, as the site's: read from the app, so there is one copy.
const icon = readFileSync(path.join(ROOT, 'web/app/src/ds/app-icon.svg'));
const iconUrl = `data:image/svg+xml;base64,${icon.toString('base64')}`;

let links: ReturnType<typeof repoLinks> | null = null;
let markdown: MarkdownIt | null = null;
/** Each link to another page's anchor, to check once every page can be read. */
const anchored = new Map<string, { from: string; to: string; anchor: string }>();

function collectAnchored(md: MarkdownIt): void {
  md.core.ruler.push('salsa-anchored-links', (state) => {
    const page: string | undefined = state.env?.path;
    if (page === undefined || state.env?.salsaAnchorsOnly) return;
    const visit = (tokens: typeof state.tokens): void => {
      for (const token of tokens) {
        const href = token.type === 'link_open' ? token.attrGet('href') : null;
        if (href && !/^[a-z][a-z0-9+.-]*:/i.test(href) && !href.startsWith('/')) {
          const hash = href.indexOf('#');
          const file = hash < 0 ? '' : href.slice(0, hash).replace(/\?.*$/, '');
          const anchor = hash < 0 ? '' : decodeURIComponent(href.slice(hash + 1));
          if (anchor !== '' && (file === '' || file.endsWith('.md'))) {
            const to = file === '' ? page : path.resolve(path.dirname(page), decodeURI(file));
            anchored.set(`${page}\0${href}`, { from: page, to, anchor });
          }
        }
        if (token.children) visit(token.children);
      }
    };
    visit(state.tokens);
  });
}

/** The docs are markdown, not Vue templates: a `{{ … }}` in their text or in a code span (a Go
 * template in a docker command) is shown as written, not evaluated. Fenced code already is. */
function literalMustaches(md: MarkdownIt): void {
  const escape = (html: string): string => html.replace(/\{\{/g, '&#123;&#123;');
  for (const rule of ['text', 'code_inline'] as const) {
    const render = md.renderer.rules[rule]!;
    md.renderer.rules[rule] = (...args) => escape(render(...args));
  }
}

/** The anchors a page has: its headings', and any `id` its own HTML gives. */
function anchorsOf(md: MarkdownIt, file: string): Set<string> | null {
  let source: string;
  try {
    source = readFileSync(file, 'utf8');
  } catch {
    return null;
  }
  const found = new Set<string>();
  const visit = (tokens: ReturnType<MarkdownIt['parse']>): void => {
    for (const token of tokens) {
      const id = token.attrGet('id');
      if (id) found.add(id);
      if (token.type === 'html_block' || token.type === 'html_inline') {
        for (const m of token.content.matchAll(/\b(?:id|name)="([^"]+)"/g)) found.add(m[1]!);
      }
      if (token.children) visit(token.children);
    }
  };
  visit(md.parse(source.replace(/^---\n[\s\S]*?\n---\n/, ''), { path: file, salsaAnchorsOnly: true }));
  return found;
}

function deadAnchors(md: MarkdownIt): string[] {
  const pages = new Map<string, Set<string> | null>();
  const dead: string[] = [];
  for (const { from, to, anchor } of anchored.values()) {
    if (!pages.has(to)) pages.set(to, anchorsOf(md, to));
    const anchors = pages.get(to);
    // A page that isn't there is a dead link, which is named elsewhere.
    if (anchors && !anchors.has(anchor)) {
      dead.push(`${path.relative(ROOT, from)}: #${anchor} isn't an anchor of ${path.relative(ROOT, to)}`);
    }
  }
  return dead.sort();
}

export default defineConfig({
  srcDir: '../docs',
  srcExclude: ['reports/*/**'],
  base,
  lang: 'en',
  title: 'Salsa',
  description: 'A browser-native remote-access gateway for RDP, SSH and VNC, built for both humans and AI agents.',
  cleanUrls: true,
  head: [['link', { rel: 'icon', type: 'image/svg+xml', href: iconUrl }]],

  // A dead link between the site's pages fails the build (VitePress's own check); one to a file
  // of the repository is repo-links.ts's, in buildEnd below. The guides' `http://localhost:8443`
  // are addresses on the reader's own machine, not links to check.
  ignoreDeadLinks: [/^https?:\/\/localhost(:\d+)?(\/|$)/],

  // The pages are outside this directory (../docs), where no node_modules is above them. In the
  // server-side build a page's own imports of Vue are left as imports: the built page runs from
  // this directory, where Node finds the one Vue that VitePress renders with. (In the browser's
  // build VitePress already resolves them itself.)
  vite: {
    plugins: [
      {
        name: 'salsa-docs-vue-from-site',
        enforce: 'pre',
        resolveId(id, _importer, options) {
          if (options?.ssr && (id === 'vue' || id.startsWith('vue/'))) return { id, external: true };
          return null;
        },
      },
    ],
  },

  transformPageData(pageData) {
    const title = TITLES[pageData.relativePath];
    if (title !== undefined) pageData.title = title;
  },

  markdown: {
    anchor: { slugify: githubSlug },
    // Shiki has no grammar for Cedar policies: Rust's is the closest it has (`::`, strings, `//`).
    languageAlias: { cedar: 'rust' },
    // GitHub's markdown has no `{…}` attributes: braces in the docs' text are text (a JSON object
    // in a report's sentence), not an element's attributes.
    attrs: { disable: true },
    config(md) {
      markdown = md;
      links = repoLinks(md, { root: ROOT, docs: DOCS, github: GITHUB, branch: BRANCH, isPage });
      collectAnchored(md);
      literalMustaches(md);
    },
  },

  buildEnd() {
    const anchors = markdown === null ? [] : deadAnchors(markdown);
    const dead = links?.dead() ?? [];
    const problems = [
      ...dead.map((d) => `dead link: ${d}`),
      // A link that would open its page at the top, not at what it names.
      ...anchors.map((a) => `dead anchor: ${a}`),
    ];
    if (problems.length > 0) throw new Error(`${problems.length} dead link(s):\n${problems.map((p) => `  ${p}`).join('\n')}`);
  },

  themeConfig: {
    logo: { src: iconUrl, alt: '' },
    search: { provider: 'local' },
    outline: { level: [2, 3] },
    externalLinkIcon: true,
    socialLinks: [{ icon: 'github', link: GITHUB }],
    editLink: { pattern: `${GITHUB}/edit/${BRANCH}/docs/:path`, text: 'Edit this page on GitHub' },

    nav: [
      { text: 'Guides', link: '/guides/README', activeMatch: '^/(guides/|homelab|agent-guide)' },
      { text: 'Design', link: '/PLAN', activeMatch: '^/(PLAN|design/)' },
      { text: 'Against Guacamole', link: '/guacamole-parity' },
      { text: 'Reports', link: '/reports/scale', activeMatch: '^/reports/' },
      {
        text: 'More',
        items: [
          { text: 'Developing Salsa', link: '/development' },
          { text: 'Development recipes', link: '/dev-recipes' },
          { text: 'Vision', link: `${GITHUB}/blob/${BRANCH}/VISION.md` },
          { text: 'Releases', link: `${GITHUB}/releases` },
        ],
      },
    ],

    sidebar: [
      {
        text: 'Guides',
        items: [
          { text: 'The guides', link: '/guides/README' },
          { text: 'Using Salsa', link: '/guides/user' },
          { text: 'Administering Salsa', link: '/guides/admin' },
          { text: 'Running Salsa', link: '/guides/operator' },
          { text: 'Directing agents', link: '/guides/agents' },
          { text: 'Embedding Salsa', link: '/guides/embedding' },
          { text: 'Salsa in a homelab', link: '/homelab' },
          { text: 'For an AI agent', link: '/agent-guide' },
        ],
      },
      {
        text: 'Compared with Guacamole',
        items: [
          { text: 'Salsa against Guacamole 1.6, feature by feature', link: '/guacamole-parity' },
          { text: 'The benchmark', link: '/reports/bench' },
          { text: 'Side by side, in numbers', link: '/reports/guacamole-measures' },
          { text: 'Side by side: the report', link: '/reports/product' },
          { text: 'Seven tasks in both', link: '/reports/guacamole-walk' },
          { text: 'The same Guacamole JSON blobs at both', link: '/reports/guacamole-json' },
        ],
      },
      {
        text: 'Design',
        collapsed: true,
        items: [
          { text: 'Architecture and plan', link: '/PLAN' },
          { text: 'Security architecture', link: '/design/security' },
          { text: 'Transport and SWP', link: '/design/transport' },
          { text: 'Display and media pipeline', link: '/design/display-and-media' },
          { text: 'Input, clipboard, files, printing', link: '/design/input-clipboard-files' },
          { text: 'Terminals', link: '/design/terminal' },
          { text: 'Agent surface', link: '/design/agent-surface' },
          { text: 'The web application', link: '/design/web-app' },
          { text: 'Reliability and scale', link: '/design/reliability-and-scale' },
          { text: 'Validation', link: '/design/validation' },
          { text: 'Browser capability matrix', link: '/design/browser-matrix' },
        ],
      },
      {
        text: 'Reports',
        collapsed: true,
        items: [
          { text: 'Salsa at scale', link: '/reports/scale' },
          { text: 'Service levels under failure', link: '/reports/slo' },
          { text: 'The app in real browsers', link: '/reports/browser-matrix' },
          { text: 'Salsa in a container, on real Docker', link: '/reports/containers' },
          { text: 'The quick start on a fresh machine', link: '/reports/quick-start' },
          { text: 'The yardstick, end to end, on stand-ins', link: '/reports/yardstick' },
          { text: 'The vision, item by item', link: '/reports/vision' },
          { text: 'M1: targets, fuzzing and kill -9', link: '/reports/m1' },
          { text: 'M2: RDP on real hosts', link: '/reports/m2' },
          { text: 'M3: agent desktops and agent hosts', link: '/reports/m3' },
          { text: 'S4: the terminal engine pair', link: '/reports/s4-terminal' },
          { text: "S9: the video encoder, GPU or software", link: '/reports/s9' },
        ],
      },
      {
        text: 'Project',
        collapsed: true,
        items: [
          { text: 'Developing Salsa', link: '/development' },
          { text: 'Development recipes', link: '/dev-recipes' },
          { text: 'Source on GitHub', link: GITHUB },
        ],
      },
    ],

    footer: {
      message: 'Built from the repository\'s docs/ at every change.',
    },
  },
});
