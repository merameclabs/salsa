// Links from a page to what the site doesn't hold.
//
// The docs are written to be read in the repository: they link source files (`../crates/…`,
// `../../README.md`), directories, and a report's data (`reports/s9-repeats/…`). On the site each
// of those would be a dead link, so as a page is rendered every relative link (and picture) that
// doesn't lead to a page of the site is rewritten to the file on GitHub, at the branch the site is
// built from. A link whose file isn't in the repository at all is a dead link: each is collected,
// and the build fails naming them (the config's buildEnd).
//
// Links between the site's own pages are left alone: VitePress resolves them, and fails the build
// on a dead one itself.

import { execFileSync } from 'node:child_process';
import { existsSync, statSync } from 'node:fs';
import path from 'node:path';

import type MarkdownIt from 'markdown-it';

export interface RepoLinks {
  /** The repository's root. */
  readonly root: string;
  /** The site's source directory (docs/). */
  readonly docs: string;
  /** `https://github.com/OWNER/REPO`. */
  readonly github: string;
  /** The branch the links name. */
  readonly branch: string;
  /** Whether a markdown file under docs/ (its path from docs/, with `/`) is a page of the site. */
  readonly isPage: (fromDocs: string) => boolean;
}

/** What the repository holds: the files git tracks or would add (not ignored) that are on disk,
 * and their directories; or null outside a checkout (a source tarball), where the files on disk
 * are asked instead. A file that is on disk but ignored (a build's output, a local report) is not
 * on GitHub, so it is a dead link. */
function tracked(root: string): { files: Set<string>; dirs: Set<string> } | null {
  let out: string;
  try {
    out = execFileSync('git', ['-C', root, 'ls-files', '-z', '--cached', '--others', '--exclude-standard'], {
      encoding: 'utf8',
      maxBuffer: 256 * 1024 * 1024,
      stdio: ['ignore', 'pipe', 'ignore'],
    });
  } catch {
    return null;
  }
  const files = new Set(out.split('\0').filter((f) => f !== '' && existsSync(path.join(root, f))));
  if (files.size === 0) return null;
  const dirs = new Set<string>(['']);
  for (const f of files) {
    for (let d = path.posix.dirname(f); d !== '.' && !dirs.has(d); d = path.posix.dirname(d)) dirs.add(d);
  }
  return { files, dirs };
}

const SCHEME = /^[a-z][a-z0-9+.-]*:/i;
const PICTURE = /\.(png|jpe?g|gif|svg|webp|avif)$/i;

export function repoLinks(md: MarkdownIt, options: RepoLinks): { dead: () => string[] } {
  const git = tracked(options.root);
  const dead = new Set<string>();

  const kind = (fromRoot: string): 'file' | 'dir' | null => {
    if (git !== null) return git.files.has(fromRoot) ? 'file' : git.dirs.has(fromRoot) ? 'dir' : null;
    const abs = path.join(options.root, fromRoot);
    return !existsSync(abs) ? null : statSync(abs).isDirectory() ? 'dir' : 'file';
  };

  /** The link as the site should have it: itself, or the file on GitHub. */
  const rewritten = (href: string, page: string, picture: boolean): string => {
    if (href === '' || href.startsWith('#') || href.startsWith('/') || SCHEME.test(href)) return href;
    const at = href.search(/[?#]/);
    const target = at < 0 ? href : href.slice(0, at);
    const rest = at < 0 ? '' : href.slice(at);
    let decoded: string;
    try {
      decoded = decodeURI(target);
    } catch {
      decoded = target;
    }
    const abs = path.resolve(path.dirname(page), decoded);
    const fromRoot = path.relative(options.root, abs).split(path.sep).join('/');
    const fromDocs = path.relative(options.docs, abs).split(path.sep).join('/');
    const inDocs = !fromDocs.startsWith('..') && !path.isAbsolute(fromDocs);
    const found = fromRoot.startsWith('..') ? null : kind(fromRoot);
    if (found === null) {
      dead.add(`${path.relative(options.root, page)}: (${href}) names ${fromRoot.startsWith('..') ? 'a path outside the repository' : `${fromRoot}, which the repository doesn't hold`}`);
      // Left as an address VitePress doesn't check, so that the build names every one at its end.
      return fromRoot.startsWith('..') ? '#' : `${options.github}/blob/${options.branch}/${fromRoot}`;
    }
    if (inDocs && found === 'file') {
      // A page of the site, or a picture the page shows (Vite bundles it).
      if (/\.md$/i.test(fromDocs) && options.isPage(fromDocs)) return href;
      if (picture && PICTURE.test(fromDocs)) return href;
    }
    const where = found === 'dir' ? 'tree' : 'blob';
    const url = `${options.github}/${where}/${options.branch}/${fromRoot.split('/').map(encodeURIComponent).join('/')}`;
    // A picture is shown, so it is asked for as itself, not as GitHub's page about it.
    return picture ? `${url}?raw=true` : `${url}${rest}`;
  };

  md.core.ruler.push('salsa-repo-links', (state) => {
    const page: string | undefined = state.env?.path;
    if (page === undefined) return;
    const visit = (tokens: typeof state.tokens): void => {
      for (const token of tokens) {
        if (token.type === 'link_open') {
          const href = token.attrGet('href');
          if (href !== null) token.attrSet('href', rewritten(href, page, false));
        } else if (token.type === 'image') {
          const src = token.attrGet('src');
          if (src !== null) token.attrSet('src', rewritten(src, page, true));
        }
        if (token.children) visit(token.children);
      }
    };
    visit(state.tokens);
  });

  return { dead: () => [...dead].sort() };
}
