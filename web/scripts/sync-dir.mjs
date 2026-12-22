// Makes a directory hold what another holds, touching only what differs:
//
//   node web/scripts/sync-dir.mjs FROM TO
//
// The web build (build-dist.mjs) builds into a directory of its own, then syncs web/dist from it.
// A file whose bytes are the same is left alone, its mtime too: salsa-web's build.rs says
// `rerun-if-changed=web/dist`, and cargo compares mtimes, so a build that rewrote every file made
// every cargo build that embeds web/dist (the release build, clippy, the tests) recompile
// salsa-web and relink salsa, 26 s each time, though nothing had changed.
//
// TO is changed in place and never removed: a running `salsa serve --web-root` (just dev-ssh)
// holds its sandbox's Landlock rule on the directory's inode, so a directory deleted and made
// again is one it can no longer read, and every /app/ path answers 404 until it restarts.
// A changed file is written beside its place and renamed over it, so a page
// served meanwhile gets the old file or the new, never half of one; the pages (*.html) are written
// after the files they load, and what is gone is removed last.

import { mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';

/** The regular files and directories under `dir`, by their path relative to it ('/'-separated),
 * each 'file' or 'dir'. Anything else (a symlink) is 'other'. */
function entries(dir) {
  const out = new Map();
  const walk = (rel) => {
    for (const d of readdirSync(path.join(dir, rel), { withFileTypes: true })) {
      const p = rel === '' ? d.name : `${rel}/${d.name}`;
      const kind = d.isDirectory() ? 'dir' : d.isFile() ? 'file' : 'other';
      out.set(p, kind);
      if (kind === 'dir') walk(p);
    }
  };
  walk('');
  return out;
}

/** Makes `to` hold exactly what `from` holds (its regular files and directories), changing only
 * what differs. `to` is made when it doesn't exist and is never removed. Returns what it wrote and
 * what it removed, in the order it did so (paths relative to `to`). */
export function syncDir(from, to) {
  const want = entries(from);
  for (const [p, kind] of want) {
    if (kind === 'other') throw new Error(`${path.join(from, p)} is neither a file nor a directory`);
  }
  mkdirSync(to, { recursive: true });
  let have = entries(to);
  const written = [];
  const removed = [];
  const remove = (p) => {
    rmSync(path.join(to, p), { recursive: true, force: true });
    removed.push(p);
  };
  // What is in the way of what comes: a file where a directory goes, or the other way round.
  for (const [p, kind] of want) {
    if (have.has(p) && have.get(p) !== kind) remove(p);
  }
  if (removed.length > 0) have = entries(to);
  const files = [...want].filter(([, kind]) => kind === 'file').map(([p]) => p);
  const pagesLast = [...files.filter((p) => !p.endsWith('.html')), ...files.filter((p) => p.endsWith('.html'))];
  for (const [p, kind] of want) {
    if (kind === 'dir' && !have.has(p)) mkdirSync(path.join(to, p), { recursive: true });
  }
  for (const p of pagesLast) {
    const bytes = readFileSync(path.join(from, p));
    const dest = path.join(to, p);
    if (have.get(p) === 'file' && readFileSync(dest).equals(bytes)) continue;
    const tmp = path.join(path.dirname(dest), `.${path.basename(dest)}.sync-${process.pid}`);
    writeFileSync(tmp, bytes);
    renameSync(tmp, dest);
    written.push(p);
  }
  // What is gone. A directory comes before what is under it, which goes with it.
  for (const p of entries(to).keys()) {
    const parent = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '';
    if (!want.has(p) && (parent === '' || want.has(parent))) remove(p);
  }
  return { written, removed };
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === import.meta.filename) {
  const [from, to] = process.argv.slice(2);
  if (from === undefined || to === undefined || process.argv.length !== 4) {
    console.error('usage: node web/scripts/sync-dir.mjs FROM TO');
    process.exit(2);
  }
  const { written, removed } = syncDir(path.resolve(from), path.resolve(to));
  console.log(`synced ${to}: ${written.length} written, ${removed.length} removed`);
}
