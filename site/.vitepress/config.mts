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
// passes from actions/configure-pages); DOCS_BRANCH the branch its GitHub links name; DOCS_ORIGIN
// the origin its pages name themselves by (the canonical link, the social card, the sitemap).
//
// The home page (docs/index.md) is the one page written for the site: its clips and the measured
// table are the theme's components (theme/Clip.vue, theme/HomeBench.vue).

import { copyFileSync, existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import type MarkdownIt from 'markdown-it';
import { defineConfig, type DefaultTheme, type HeadConfig } from 'vitepress';

import { repoLinks } from './repo-links.ts';

const ROOT = fileURLToPath(new URL('../../', import.meta.url));
const DOCS = path.join(ROOT, 'docs');
const GITHUB = 'https://github.com/merameclabs/salsa';
const BRANCH = process.env['DOCS_BRANCH'] || 'main';

let base = process.env['DOCS_BASE'] || '/salsa/';
if (!base.startsWith('/')) base = `/${base}`;
if (!base.endsWith('/')) base = `${base}/`;
const ORIGIN = (process.env['DOCS_ORIGIN'] || 'https://merameclabs.github.io').replace(/\/+$/, '');
const SITE = `${ORIGIN}${base}`;

const TAGLINE = 'Remote desktops and terminals in the browser, for people and AI agents';
const DESCRIPTION =
  'Salsa is a gateway for RDP, SSH and VNC in one binary, with its web client inside. People open sessions in a browser tab; AI agents work the same computers, and a person can watch, confirm an action or take over.';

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

/** A page's description for search engines and link previews: its `description` if it has one,
 * else its first paragraph of prose, as text, cut at a word to about 160 characters. */
function describe(file: string): string | null {
  let source: string;
  try {
    source = readFileSync(file, 'utf8');
  } catch {
    return null;
  }
  const blocks = source
    .replace(/^---\n[\s\S]*?\n---\n/, '')
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/^(```|~~~)[\s\S]*?^\1.*$/gm, '')
    .split(/\n\s*\n/);
  for (const block of blocks) {
    const first = block.trimStart();
    // Not prose: a heading, a picture, raw HTML, a table, a list, a quote, a rule.
    if (first === '' || /^(#|!\[|<|\||[-*+] |\d+[.)] |>|---|\[!\[)/.test(first)) continue;
    const text = first
      .replace(/!\[[^\]]*\]\([^)]*\)/g, '')
      .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
      .replace(/<[^>]+>/g, '')
      .replace(/[`*]|(?<![\p{L}\p{N}])_|_(?![\p{L}\p{N}])/gu, '')
      .replace(/\s+/g, ' ')
      .trim();
    if (text.length < 40) continue;
    if (text.length <= 160) return text;
    const sentence = text.slice(0, 161).match(/^(.{60,}?[.?!])(?= )/u);
    if (sentence) return sentence[1]!;
    return `${text.slice(0, 157).replace(/\s+\S*$/, '')}…`;
  }
  return null;
}

// The app's own mark, as the site's logo and icon: read from the app, so there is one copy.
const icon = readFileSync(path.join(ROOT, 'web/app/src/ds/icon.svg'));
const iconUrl = `data:image/svg+xml;base64,${icon.toString('base64')}`;
/** What the build puts at the site's root: the app's PNG icons, and the card a shared link shows. */
const ROOT_FILES: Record<string, string> = {
  'icon-192.png': 'web/app/public/icons/icon-192.png',
  'apple-touch-icon.png': 'web/app/public/icons/apple-touch-icon.png',
  'social-card.png': 'site/social-card.png',
};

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

// The navigation, by reader, with the reference pages between the operator's and the agents'. A page under docs/ that isn't here is named when the site is built,
// and an entry whose page isn't there fails the build (navProblems, below).
const sidebar: DefaultTheme.SidebarItem[] = [
  {
    text: 'Start',
    items: [
      { text: 'What Salsa is', link: '/' },
      { text: 'Quick start', link: `${GITHUB}#quick-start` },
      { text: 'The guides', link: '/guides/README' },
    ],
  },
  {
    text: 'Use',
    items: [{ text: 'Using Salsa', link: '/guides/user' }],
  },
  {
    text: 'Administer',
    items: [{ text: 'Administering Salsa', link: '/guides/admin' }],
  },
  {
    text: 'Run',
    items: [
      { text: 'Running Salsa', link: '/guides/operator' },
      { text: 'Salsa in a homelab', link: '/homelab' },
      { text: 'Keeping Salsa running', link: '/guides/operator-upkeep' },
      { text: 'The Salsa client', link: '/guides/operator-clients' },
      { text: 'Providers and notifications', link: '/guides/operator-agents' },
      { text: 'Recordings and telemetry', link: '/guides/operator-records' },
      { text: 'Several nodes', link: '/guides/operator-cluster' },
      { text: 'Guacamole JSON sign-in', link: '/guides/operator-guacamole-json' },
    ],
  },
  {
    text: 'Reference',
    items: [
      { text: 'Configuration and CLI', link: '/guides/operator-reference' },
      { text: 'Desktops: VNC and RDP', link: '/desktops' },
      { text: 'Recordings and the audit log', link: '/recordings' },
      { text: 'Embedding, video and sandboxes', link: '/server-reference' },
    ],
  },
  {
    text: 'Agents',
    items: [
      { text: 'Directing agents', link: '/guides/agents' },
      { text: 'Agent hosts, policy and limits', link: '/agent-reference' },
      { text: 'The page an agent reads', link: '/agent-guide' },
    ],
  },
  {
    text: 'Embed',
    items: [{ text: 'Embedding Salsa', link: '/guides/embedding' }],
  },
  {
    text: 'Compare and evaluate',
    collapsed: false,
    items: [
      { text: 'What was measured', link: '/reports/README' },
      { text: 'Guacamole, feature by feature', link: '/guacamole-parity' },
      { text: 'Guacamole, measured', link: '/reports/bench' },
      { text: 'Salsa at scale', link: '/reports/scale' },
      { text: 'Service levels under failure', link: '/reports/slo' },
      { text: 'The app in real browsers', link: '/reports/browser-matrix' },
      { text: 'Guacamole JSON, at both', link: '/reports/guacamole-json' },
      { text: 'Agents on real tasks', link: '/reports/yardstick' },
    ],
  },
  {
    text: 'Architecture',
    collapsed: true,
    items: [
      { text: 'Architecture', link: '/PLAN' },
      { text: 'Security', link: '/design/security' },
      { text: 'Transport', link: '/design/transport' },
      { text: 'Display and media', link: '/design/display-and-media' },
      { text: 'Input, clipboard, files', link: '/design/input-clipboard-files' },
      { text: 'Terminals', link: '/design/terminal' },
      { text: 'Agent surface', link: '/design/agent-surface' },
      { text: 'The web application', link: '/design/web-app' },
      { text: 'Reliability and scale', link: '/design/reliability-and-scale' },
      { text: 'Validation', link: '/design/validation' },
      { text: 'What Salsa needs of a browser', link: '/design/browser-matrix' },
    ],
  },
  {
    text: 'Contribute',
    collapsed: true,
    items: [
      { text: 'Developing Salsa', link: '/development' },
      { text: 'Development recipes', link: '/dev-recipes' },
      { text: 'Contributing', link: `${GITHUB}/blob/${BRANCH}/CONTRIBUTING.md` },
      { text: 'Security policy', link: `${GITHUB}/blob/${BRANCH}/SECURITY.md` },
    ],
  },
];

const nav: DefaultTheme.NavItem[] = [
  {
    text: 'Guides',
    activeMatch: '^/(guides/(README|user|admin|operator|embedding)|homelab|desktops|recordings|server-reference)',
    items: [
      { text: 'Use Salsa', link: '/guides/user' },
      { text: 'Administer it', link: '/guides/admin' },
      { text: 'Run the server', link: '/guides/operator' },
      { text: 'Embed it', link: '/guides/embedding' },
      { text: 'All the guides', link: '/guides/README' },
    ],
  },
  { text: 'Agents', link: '/guides/agents', activeMatch: '^/(guides/agents|agent-)' },
  { text: 'Compare', link: '/guacamole-parity', activeMatch: '^/(guacamole-parity|reports/)' },
  { text: 'Architecture', link: '/PLAN', activeMatch: '^/(PLAN|design/)' },
  {
    text: 'Project',
    items: [
      { text: 'Developing Salsa', link: '/development' },
      { text: 'Contributing', link: `${GITHUB}/blob/${BRANCH}/CONTRIBUTING.md` },
      { text: 'Vision', link: `${GITHUB}/blob/${BRANCH}/VISION.md` },
      { text: 'Releases', link: `${GITHUB}/releases` },
    ],
  },
];

/** Every link of the navigation that is a page of the site, as its file under docs/. */
function navPages(): Map<string, string> {
  const found = new Map<string, string>();
  const visit = (items: readonly { text?: string; link?: string; items?: unknown }[]): void => {
    for (const item of items) {
      if (typeof item.link === 'string' && item.link.startsWith('/')) {
        const page = item.link.replace(/[?#].*$/, '').replace(/^\//, '');
        found.set(page === '' ? 'index.md' : `${page}.md`, item.text ?? item.link);
      }
      if (Array.isArray(item.items)) visit(item.items);
    }
  };
  visit(sidebar);
  visit(nav as { text?: string; link?: string; items?: unknown }[]);
  return found;
}

/** The pages the build rendered, from docs/, to hold the navigation to them. */
const rendered = new Set<string>();

function navProblems(): { dead: string[]; unlisted: string[] } {
  const listed = navPages();
  const dead = [...listed]
    .filter(([page]) => !existsSync(path.join(DOCS, page)))
    .map(([page, text]) => `site/.vitepress/config.mts: the navigation's "${text}" names docs/${page}, which isn't there`);
  const inSidebar = new Set<string>();
  const visit = (items: readonly DefaultTheme.SidebarItem[]): void => {
    for (const item of items) {
      if (item.link?.startsWith('/')) inSidebar.add(item.link === '/' ? 'index.md' : `${item.link.slice(1)}.md`);
      if (item.items) visit(item.items);
    }
  };
  visit(sidebar);
  const unlisted = [...rendered].filter((page) => !inSidebar.has(page)).sort();
  return { dead: dead.sort(), unlisted };
}

export default defineConfig({
  srcDir: '../docs',
  srcExclude: ['reports/*/**'],
  base,
  lang: 'en',
  title: 'Salsa',
  description: DESCRIPTION,
  cleanUrls: true,
  sitemap: { hostname: SITE },
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: iconUrl }],
    ['link', { rel: 'icon', type: 'image/png', sizes: '192x192', href: `${base}icon-192.png` }],
    ['link', { rel: 'apple-touch-icon', href: `${base}apple-touch-icon.png` }],
    ['meta', { name: 'theme-color', content: '#f7f7f8', media: '(prefers-color-scheme: light)' }],
    ['meta', { name: 'theme-color', content: '#111113', media: '(prefers-color-scheme: dark)' }],
    ['meta', { property: 'og:site_name', content: 'Salsa' }],
    ['meta', { property: 'og:type', content: 'website' }],
    ['meta', { property: 'og:image', content: `${SITE}social-card.png` }],
    ['meta', { property: 'og:image:width', content: '1200' }],
    ['meta', { property: 'og:image:height', content: '630' }],
    ['meta', { property: 'og:image:alt', content: `Salsa: ${TAGLINE}` }],
    ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
  ],

  // A dead link between the site's pages fails the build (VitePress's own check); one to a file
  // of the repository is repo-links.ts's, in buildEnd below. The guides' `http://localhost:8443`
  // are addresses on the reader's own machine, not links to check.
  ignoreDeadLinks: [/^https?:\/\/localhost(:\d+)?(\/|$)/],

  // The pages are outside this directory (../docs), where no node_modules is above them. In the
  // server-side build a page's own imports of Vue are left as imports: the built page runs from
  // this directory, where Node finds the one Vue that VitePress renders with. (In the browser's
  // build VitePress already resolves them itself.)
  // A clip's files, named beside the page as a picture's are (`<Clip poster="guides/images/…">`),
  // are bundled as a picture's are. An `https:` address is left as it is.
  vue: {
    template: {
      transformAssetUrls: {
        video: ['src', 'poster'],
        source: ['src'],
        img: ['src'],
        image: ['xlink:href', 'href'],
        use: ['xlink:href', 'href'],
        Clip: ['webm', 'webp', 'poster'],
      },
    },
  },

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
    rendered.add(pageData.relativePath);
    const title = TITLES[pageData.relativePath];
    if (title !== undefined) pageData.title = title;
    if (!pageData.frontmatter['description']) {
      const description = describe(path.join(DOCS, pageData.relativePath));
      if (description !== null) pageData.description = description;
    }
  },

  // What a shared link shows, and the one address each page is known by.
  transformHead({ pageData, title, description }) {
    if (pageData.isNotFound) return [];
    const at = pageData.relativePath.replace(/(^|\/)index\.md$/, '$1').replace(/\.md$/, '');
    const url = `${SITE}${at}`;
    const head: HeadConfig[] = [
      ['link', { rel: 'canonical', href: url }],
      ['meta', { property: 'og:url', content: url }],
      ['meta', { property: 'og:title', content: title }],
      ['meta', { property: 'og:description', content: description }],
    ];
    return head;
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

  buildEnd(site) {
    for (const [name, from] of Object.entries(ROOT_FILES)) copyFileSync(path.join(ROOT, from), path.join(site.outDir, name));
    const anchors = markdown === null ? [] : deadAnchors(markdown);
    const dead = links?.dead() ?? [];
    const navigation = navProblems();
    if (navigation.unlisted.length > 0) {
      console.warn(`\n${navigation.unlisted.length} page(s) the sidebar doesn't list:\n${navigation.unlisted.map((p) => `  docs/${p}`).join('\n')}`);
    }
    const problems = [
      ...dead.map((d) => `dead link: ${d}`),
      ...navigation.dead.map((d) => `dead link: ${d}`),
      // A link that would open its page at the top, not at what it names.
      ...anchors.map((a) => `dead anchor: ${a}`),
    ];
    if (problems.length > 0) throw new Error(`${problems.length} dead link(s):\n${problems.map((p) => `  ${p}`).join('\n')}`);
  },

  themeConfig: {
    logo: { src: iconUrl, alt: '' },
    siteTitle: 'Salsa',
    search: { provider: 'local' },
    outline: { level: [2, 3] },
    externalLinkIcon: true,
    socialLinks: [{ icon: 'github', link: GITHUB }],
    editLink: { pattern: `${GITHUB}/edit/${BRANCH}/docs/:path`, text: 'Edit this page on GitHub' },

    nav,
    sidebar,

    footer: {
      message: `Released under the <a href="${GITHUB}/blob/${BRANCH}/LICENSE">Business Source License 1.1</a>.`,
      copyright: '© 2026 Meramec Labs',
    },
  },
});
