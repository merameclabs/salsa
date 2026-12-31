// `just bundle-size`: every bundle budget a merge holds, before a check run says so, what each
// counts is made of, and where a change's bytes went.
//
//   node web/scripts/bundle-size.mjs [--all] [--json] [--against REV]
//
// The budgets are the `metric bundle` lines of two gates, read from them: the app's (gate 53's:
// app_entry_js_kb, app_js_kb, app_css_kb) and the packages' (gate 52's: client_js_kb,
// client_wasm_kb, elements_js_kb, page_wasm_kb). The sizes are each gate's own script's answer
// (the bundle.sh in its directory under checks/), so they are 53.bundle's and 52.bundle's numbers
// to the byte. The app's
// are read from a build of the app (the recipe's own, into a directory of its own:
// BUNDLE_SIZE_ROOT, whose web/dist/app it is and whose web/packages is the checkout's, so that the
// web/dist a running server serves, `just e2e`'s say, is left alone; web/dist itself without it),
// the packages' from their dist/. A budget with under 2% of its limit left is marked NEAR: the
// next change may not fit, and 53.bundle.room (bundle-room.mjs) tells the change that takes one of
// the app's there before it lands.
//
// Then the app is built again in memory (Vite's API, nothing written), and each entry of the two
// packages (build-package.mjs), and the bundles' graphs give, for each budget, the files it counts
// and their largest modules:
// - app_entry_js_kb: the entry's chunks (index.html's chunk and its static imports, as bundle.sh
//   follows them);
// - app_js_kb: every chunk of the app (assets/*.js);
// - app_css_kb: the style sheets (assets/*.css), and the CSS files each is made from;
// - client_js_kb, elements_js_kb: the package's dist/*.js, and the sources each was built from;
// - client_wasm_kb, page_wasm_kb: the WebAssembly modules (files alone).
// For a module: its gzip -9 alone, and about what moving it out of its chunk would save (the chunk's
// modules gzipped with and without it). Both are of a module's code before its chunk is minified, so
// they say which module is large, not the bytes it has of the budget. A package's dist file (packages/*/dist/*.js, which the app's
// build sees as one module) is opened into the sources it was built from: that entry of the package
// is built again in memory too, and must be the file on the disk. So a module
// that is **in two chunks** shows, with each copy's size: the app once carried three list elements
// twice (4.3 kB), in two dist files of one package, and nothing but a build compared chunk by chunk
// said so. `--all` lists every module, chunk and copy, `--json` prints all of it as JSON. It exits 1
// when a size is over its limit.
//
// `--against REV` says where a change's bytes went: in place of the largest modules, for each
// budget, the files and the modules that grew or shrank since REV, the most bytes first, a new
// module by its name and size. REV's web/ is the merge base of HEAD and REV (what this change
// started from: main's later merges aren't its bytes), exported to a scratch and built
// there as 53.bundle.room builds main's (bundle-room.mjs: this checkout's node_modules and
// codecs, a few seconds), then read as this checkout's is. A file's bytes are the budget's own; a
// module's are of its code alone before its chunk is minified, as above (about a quarter more than
// it has of the budget), so the files say how much and the modules say where.

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import { gzip, gzipSync } from 'node:zlib';

const WEB = path.join(import.meta.dirname, '..');
const ROOT = path.join(WEB, '..');
/** The gates that hold a bundle's size: its `metric bundle` lines are the limits, its
 * bundle.sh prints the sizes. */
const GATES = {
  app: { dir: path.join(ROOT, 'checks', '53-the-app-shell-design-system'), name: "gate 53's" },
  packages: { dir: path.join(ROOT, 'checks', '52-embeddable-viewer-the-client-library'), name: "gate 52's" },
};
/** The packages whose dist/*.js a budget counts, by the budget's field. */
const PACKAGE = { client_js_kb: 'client', elements_js_kb: 'elements' };
const TOP = 15;

/** A budget with less than this share of its limit left is NEAR. */
export const NEAR = 0.02;

/** What a size leaves of its limit: { room, share (of the limit), over, near }. */
export function roomOf(size, limit) {
  const room = limit - size;
  return { room, share: room / limit, over: room < 0, near: room / limit < NEAR };
}

/** What a budget counts, for a person. */
const WHAT = {
  app_entry_js_kb: 'the JavaScript /app/ loads before any session',
  app_js_kb: "all of the app's JavaScript",
  app_css_kb: "the app's CSS",
  client_js_kb: "@salsa/client's dist JavaScript",
  client_wasm_kb: "@salsa/client's WebAssembly modules",
  elements_js_kb: "@salsa/elements' dist JavaScript",
  page_wasm_kb: "the WebAssembly the app's sessions load",
};

/** A gate's `metric bundle KEY .FIELD le LIMIT UNIT "…"` lines: [{ key, field, limit, unit }]. */
export function limits(gateText, gate = "gate 53's") {
  const found = [];
  for (const m of gateText.matchAll(/^metric bundle (\S+) \.(\S+) le ([\d.]+) (\S+)/gm)) {
    found.push({ key: m[1], field: m[2], limit: Number(m[3]), unit: m[4] });
  }
  if (found.length === 0) throw new Error(`${gate} gate.sh has no \`metric bundle\` line`);
  return found;
}

/** What index.html loads first: its module scripts and its modulepreloads, as files under /app/
 * (`assets/ds-1.js`), each once and in its order, as bundle.sh reads them. */
export function htmlRoots(html) {
  const scripts = [...html.matchAll(/<script[^>]*\btype="module"[^>]*\bsrc="\/app\/([^"]+)"/g)].map((m) => m[1]);
  const preloads = [...html.matchAll(/<link[^>]*\brel="modulepreload"[^>]*\bhref="\/app\/([^"]+)"/g)].map((m) => m[1]);
  return [...new Set([...scripts, ...preloads])];
}

/** The entry's chunks: the chunks `roots` names (what index.html loads, `htmlRoots`), and every
 * chunk they import statically, each once, in the order they're reached. `chunks` maps a file
 * name to its chunk. (index.html's scripts, not an entry chunk: main.tsx is in the design system's
 * chunk, which isn't one, with the lists' chunk a script of the page too.) */
export function entryChunks(chunks, roots) {
  if (roots.length === 0) throw new Error('index.html loads no module');
  const seen = [];
  const todo = [...roots];
  while (todo.length > 0) {
    const file = todo.shift();
    if (seen.includes(file)) continue;
    const chunk = chunks.get(file);
    if (chunk === undefined) throw new Error(`${file}, which the entry loads, isn't in the bundle`);
    seen.push(file);
    todo.push(...chunk.imports);
  }
  return seen;
}

/** What's wrong when web/dist/app (what bundle.sh read) isn't the build the graph is of: its
 * index.html (`html`) must load what this build's (`built`) loads, and its assets hold the entry's
 * chunks (`files`). `has(file)` says whether web/dist/app holds a file. */
export function staleness(html, built, files, has) {
  const [on, want] = [htmlRoots(html), htmlRoots(built)];
  const wrong = [];
  if (on.join() !== want.join()) wrong.push(`its index.html loads ${on.join(', ') || 'no module'}, this build ${want.join(', ')}`);
  for (const f of files) if (!has(f)) wrong.push(`it has no ${f}`);
  return wrong;
}

/** What's wrong when web/dist/app's assets of one kind (`onDisk`: its assets/*.js, say) aren't
 * this build's (`built`): a file's name carries its content's hash, so the names say it. */
export function staleAssets(built, onDisk) {
  return [
    ...built.filter((f) => !onDisk.includes(f)).map((f) => `it has no ${f}`),
    ...onDisk.filter((f) => !built.includes(f)).map((f) => `its ${f} isn't in this build`),
  ];
}

const gz = (text) => gzipSync(text, { level: 9 }).length;

/** A file's bytes of its budget: `gzip -9 -c FILE`, as the gates' bundle.sh count it (the command,
 * not zlib: the two differ by up to half a percent, 147 bytes of elements_js_kb's 36 kB). */
const gzipped = (file) => execFileSync('gzip', ['-9', '-c', file], { encoding: 'buffer', maxBuffer: 1 << 28 }).length;

/** A package's dist file by its path: [package, file], or null for anything else. */
export function distFile(id) {
  const m = /[/\\]packages[/\\]([^/\\]+)[/\\]dist[/\\]([^/\\]+\.js)$/.exec(id.replace(/\?.*$/, ''));
  return m === null ? null : [m[1], m[2]];
}

/** A module's rendered code, its first line as a build run from the repository's root writes it.
 * The bundler starts a module with a comment that names it by its path from where the build ran
 * (`// web/app/src/x.ts`), and a module's gzip counts it: so the build of another tree (`web`: a
 * commit's, in a scratch), or one run from another directory, would differ in every module by its
 * path's length (65 bytes each, of a scratch in /tmp). */
export function sameHeader(id, code, web = WEB) {
  const m = /^\/\/ ([^\n]*)\n/.exec(code);
  if (m === null) return code;
  const named = m[1].replace(/^(\.\.\/)+/, '');
  const full = [id, id.replace(/\?.*$/, '')].find((x) => named !== '' && x.endsWith(named));
  if (full === undefined) return code;
  const nm = full.lastIndexOf('/node_modules/');
  const inWeb = path.isAbsolute(full) ? path.relative(web, full) : '..';
  if (nm < 0 && inWeb.startsWith('..')) return code;
  return `// web${nm >= 0 ? full.slice(nm) : `/${inWeb}`}\n${code.slice(m[0].length)}`;
}

/** A chunk's modules as they are counted: [{ id, code, rendered, via? }]. A package's dist file
 * among them that `dists` knows (its id, and the modules it was built from) is replaced by those,
 * each `via` the file. `web` is the tree they were built in (`sameHeader`). */
export function partsOf(chunk, dists = new Map(), web = WEB) {
  const parts = [];
  for (const [id, m] of Object.entries(chunk.modules)) {
    const inner = dists.get(id);
    if (inner === undefined) {
      if (m.code) parts.push({ id, code: sameHeader(id, m.code, web), rendered: m.renderedLength });
      continue;
    }
    for (const [source, s] of Object.entries(inner)) {
      if (s.code) parts.push({ id: source, code: sameHeader(source, s.code, web), rendered: s.renderedLength, via: id });
    }
  }
  return parts;
}

/** `gz`, on libuv's threads: the same zlib at the same level, so the same bytes, and the many
 * gzips of a chunk's modules (`modulesOf`) done side by side, not one after the other. */
const gzipAsync = promisify(gzip);
const gzOff = async (text) => (await gzipAsync(text, { level: 9 })).length;

/** Runs `tasks` (functions that return a promise), at most `width` at a time: their answers in order. */
async function inTurn(tasks, width = 4) {
  const out = new Array(tasks.length);
  let next = 0;
  const worker = async () => {
    while (next < tasks.length) {
      const i = next++;
      out[i] = await tasks[i]();
    }
  };
  await Promise.all(Array.from({ length: Math.min(width, tasks.length) }, worker));
  return out;
}

/** modulesOf's answers by what they are made from (each part's code, in order): a chunk that two
 * budgets count (the entry's, in app_entry_js_kb and in app_js_kb) is gzipped once, and so is a
 * chunk that two trees built alike (`--against`'s scratch and this checkout: sameHeader makes their
 * code one). A module's id, rendered length (which counts the bundler's header, the tree's path)
 * and dist file only go with its answer, and are put back from the chunk asked about. */
const modulesBy = new Map();

/** A chunk's modules, largest first: { id, rendered, alone, saves, via? } in bytes. `saves` is gzip
 * of the chunk's modules less gzip of them without this one: about what moving it out would save.
 * `dists` opens a package's dist file into its sources (`partsOf`), built in the tree `web`. A gzip
 * of the chunk for each of its modules is most of `just bundle-size`'s time: they run side by side,
 * and a chunk with the same parts as one already done isn't done again. */
export async function modulesOf(chunk, dists = new Map(), web = WEB) {
  const parts = partsOf(chunk, dists, web);
  const key = createHash('sha256').update(JSON.stringify(parts.map((p) => p.code))).digest('hex');
  if (!modulesBy.has(key)) modulesBy.set(key, measured(parts.map((p) => p.code)));
  return (await modulesBy.get(key)).map(({ i, alone, saves }) => {
    const p = parts[i];
    return { id: p.id, rendered: p.rendered, alone, saves, ...(p.via === undefined ? {} : { via: p.via }) };
  });
}

/** Each of `codes`' gzip alone and what it saves ({ i, alone, saves }, `i` its place in `codes`),
 * largest first; of two alike, the earlier first. */
async function measured(codes) {
  const all = await gzOff(codes.join('\n'));
  const each = await inTurn(
    codes.map((code, i) => async () => ({
      i,
      alone: gz(code),
      saves: all - (await gzOff(codes.filter((_, j) => j !== i).join('\n'))),
    })),
  );
  return each.sort((a, b) => b.saves - a.saves || b.alone - a.alone);
}

/** The modules that are there more than once (in two chunks, or in two dist files of one chunk),
 * of `modules` ([{ id, alone, chunk, via? }]): [{ id, copies: [{ chunk, via?, alone }], extra }],
 * the most bytes first. `extra` is every copy but the largest: about what carrying it once saves. */
export function twice(modules) {
  const byId = new Map();
  for (const m of modules) byId.set(m.id, [...(byId.get(m.id) ?? []), m]);
  return [...byId]
    .filter(([, copies]) => copies.length > 1)
    .map(([id, copies]) => {
      const sorted = copies
        .map((c) => ({ chunk: c.chunk, ...(c.via === undefined ? {} : { via: c.via }), alone: c.alone }))
        .sort((a, b) => b.alone - a.alone || a.chunk.localeCompare(b.chunk));
      return { id, copies: sorted, extra: sorted.slice(1).reduce((sum, c) => sum + c.alone, 0) };
    })
    .sort((a, b) => b.extra - a.extra || a.id.localeCompare(b.id));
}

/** A module's id as a person reads it: relative to web/ (`web`: the tree it was built in), a
 * package's by its name. A short id is left as it is. */
export function shortId(id, web = WEB) {
  const clean = id.replace(/^\0/, '').replace(/\?.*$/, '');
  const nm = clean.lastIndexOf('/node_modules/');
  if (nm >= 0) return clean.slice(nm + '/node_modules/'.length);
  return path.isAbsolute(clean) ? path.relative(web, clean) : clean;
}

const kB = (bytes, digits = 2) => (bytes / 1000).toFixed(digits);

/** A budget's line: its size against its limit, the room, and NEAR or OVER. */
export function roomLine({ key, limit, unit }, size) {
  const { room, share, over, near } = roomOf(size, limit);
  return (
    `${key.padEnd(16)} ${size.toFixed(3).padStart(8)} ${unit} of ${limit} ${unit}: ` +
    (over
      ? `OVER by ${(-room).toFixed(3)} ${unit}`
      : `${room.toFixed(3)} ${unit} of room` + (near ? ` NEAR (${(share * 100).toFixed(1)}% of the limit, under ${NEAR * 100}%)` : ''))
  );
}

/** The lines `just bundle-size` prints, and whether every size is within its limit.
 * - `budget`: the gates' limits; `sizes`: their bundle.sh's answers.
 * - `parts`: for a budget's field, what it counts: { files: [{ file, gzip }], modules: [{ id,
 *   alone, saves, chunk }] }, both largest first (no module for WebAssembly). A budget with no part
 *   gets its first line alone.
 * - `copies`: `twice`'s answer for the app's JavaScript, shown under app_js_kb. */
export function report({ sizes, budget, parts = {}, copies = [], all }) {
  const lines = [];
  let ok = true;
  for (const { key, field, limit, unit } of budget) {
    const size = sizes[field];
    if (typeof size !== 'number') throw new Error(`bundle.sh printed no ${field}`);
    if (roomOf(size, limit).over) ok = false;
    lines.push(roomLine({ key, limit, unit }, size));
  }
  for (const { key, field } of budget) {
    const part = parts[field];
    if (part === undefined) continue;
    const files = all ? part.files : part.files.slice(0, field === 'app_entry_js_kb' ? part.files.length : TOP);
    const named = files.map((c) => `${c.file} ${kB(c.gzip, 3)} kB`).join(', ');
    lines.push(
      '',
      field === 'app_entry_js_kb'
        ? `The entry's chunks (gzip -9 each): ${named}`
        : `${key}, ${WHAT[field] ?? field}: ${part.files.length} file${part.files.length === 1 ? '' : 's'} (gzip -9 each, the largest first): ${named}` +
            (part.files.length > files.length ? `, … and ${part.files.length - files.length} more (--all)` : ''),
    );
    const shown = all ? part.modules : part.modules.slice(0, TOP);
    const [what, where] = field === 'app_css_kb' ? ['CSS files', 'file (sheet)'] : PACKAGE[field] ? ['modules', 'module (file)'] : ['modules', 'module (chunk)'];
    if (part.modules.length > 0) {
      lines.push(
        field === 'app_css_kb'
          ? `Its ${all ? '' : `${shown.length} `}largest ${what}, in kB: gzip -9 of each as it is written (the build minifies it) alone, and about what its sheet saves without it`
          : `Its ${all ? '' : `${shown.length} `}largest ${what}, in kB: gzip -9 alone, and about what moving it out of its ${PACKAGE[field] ? 'file' : 'chunk'} saves`,
        `  ${'alone'.padStart(6)} ${'saves'.padStart(6)}  ${where}`,
      );
      for (const m of shown) {
        lines.push(`  ${kB(m.alone).padStart(6)} ${kB(m.saves).padStart(6)}  ${shortId(m.id)} (${m.chunk})`);
      }
      if (!all && part.modules.length > shown.length) lines.push(`  … and ${part.modules.length - shown.length} more (--all)`);
    }
    if (field !== 'app_js_kb') continue;
    if (copies.length === 0) {
      lines.push('No module is in two chunks.');
      continue;
    }
    // A copy of under 100 bytes is a bundler's helper, which every file built alone has: --all.
    const large = all ? copies : copies.filter((c) => c.extra >= 100).slice(0, TOP);
    lines.push(
      `In two chunks: ${copies.length} module${copies.length === 1 ? '' : 's'} (${key} carries every copy), in kB: about what carrying it once saves, and each copy's gzip -9 alone`,
      `  ${'saves'.padStart(6)}  module: each copy (its chunk)`,
    );
    for (const c of large) {
      lines.push(`  ${kB(c.extra).padStart(6)}  ${shortId(c.id)}: ${c.copies.map((x) => `${kB(x.alone)} (${x.chunk})`).join(', ')}`);
    }
    if (copies.length > large.length) lines.push(`  … and ${copies.length - large.length} more, each under 0.10 kB or past the first ${TOP} (--all)`);
  }
  return { lines, ok };
}

/** An app's file without its content's hash (`assets/ds-mlyRhqSG.js` is `assets/ds-*.js`), so that
 * two builds' files are one name; a package's dist file has none. `field` is the budget's. */
export function unhashed(file, field = 'app_js_kb') {
  return field.startsWith('app_') ? file.replace(/-[A-Za-z0-9_-]{8}(\.[a-z]+)$/, '-*$1') : file;
}

/** What differs between two builds (`analyse`'s answers), for each budget: { key, field, unit,
 * was, now, files, modules }. `files` and `modules` are what grew or shrank, the most bytes first:
 * [{ name, was, now, by, in? }] in bytes, `was` null for what is new and `now` null for what is
 * gone. A file is named without its hash; a module's bytes are every copy of it the budget counts
 * (gzip -9 of each alone), and `in` the files it is in now (or was in, when it is gone). */
export function changes(before, after, budget) {
  const sums = (list, name, bytes, where) => {
    const found = new Map();
    for (const x of list ?? []) {
      const at = found.get(name(x)) ?? { bytes: 0, where: [] };
      at.bytes += bytes(x);
      const w = where(x);
      if (w !== undefined && !at.where.includes(w)) at.where.push(w);
      found.set(name(x), at);
    }
    return found;
  };
  const differ = (a, b) =>
    [...new Set([...a.keys(), ...b.keys()])]
      .map((name) => {
        const [was, now] = [a.get(name), b.get(name)];
        const where = (now ?? was).where;
        return { name, was: was?.bytes ?? null, now: now?.bytes ?? null, by: (now?.bytes ?? 0) - (was?.bytes ?? 0), ...(where.length > 0 ? { in: where.join(', ') } : {}) };
      })
      .filter((d) => d.by !== 0 || d.was === null || d.now === null)
      .sort((x, y) => Math.abs(y.by) - Math.abs(x.by) || x.name.localeCompare(y.name));
  return budget.map(({ key, field, unit }) => {
    const [a, b] = [before.parts[field], after.parts[field]];
    const files = (part) => sums(part?.files, (f) => unhashed(f.file, field), (f) => f.gzip, () => undefined);
    // A style sheet's `chunk` is its sheets' names, a module's its chunk's: each without its hash.
    const modules = (part) => sums(part?.modules, (m) => m.id, (m) => m.alone, (m) => m.chunk.split(', ').map((c) => unhashed(c, field)).join(', '));
    return { key, field, unit, was: before.sizes[field], now: after.sizes[field], files: differ(files(a), files(b)), modules: differ(modules(a), modules(b)) };
  });
}

const signed = (n, digits) => `${n < 0 ? '-' : '+'}${Math.abs(n).toFixed(digits)}`;

/** The lines `just bundle-size --against REV` prints under the budgets' own: for each budget what
 * it was at `name` (the commit, as a person reads it) and is now, and `changes`' files and modules. */
export function changeLines(changed, { name, all = false } = {}) {
  const lines = [`Since ${name}, in kB (a file's bytes are the budget's own, gzip -9; a module's are of its code alone, before its chunk is minified):`];
  for (const c of changed) {
    if (typeof c.was !== 'number' || typeof c.now !== 'number') throw new Error(`bundle.sh printed no ${c.field}`);
    const same = c.was === c.now && c.files.length === 0 && c.modules.length === 0;
    lines.push(`${c.key.padEnd(16)} ${c.now.toFixed(3).padStart(8)}, was ${c.was.toFixed(3)}: ${same ? 'the same' : c.was === c.now ? 'the same size' : signed(c.now - c.was, 3)}`);
    // A chunk none of whose modules changed still moves, by 0.1 kB or so: the minifier's names for
    // what it shares with a chunk that did change are other letters, which gzip packs otherwise.
    const touched = new Set(c.modules.flatMap((m) => (m.in ?? '').split(', ')));
    const untouched = (d) => c.modules.length > 0 && d.was !== null && d.now !== null && /\.js$/.test(d.name) && !touched.has(path.basename(d.name));
    for (const [what, list, digits] of [['files', c.files, 3], ['modules', c.modules, 2]]) {
      if (list.length === 0) continue;
      const shown = all ? list : list.slice(0, TOP);
      lines.push(`  ${what} that grew or shrank${what === 'files' ? '' : ', each with the file it is in'}:`);
      for (const d of shown) {
        const then = d.was === null ? `new, ${kB(d.now, digits)}` : d.now === null ? `gone, was ${kB(d.was, digits)}` : `${kB(d.was, digits)} to ${kB(d.now, digits)}`;
        const why = what === 'files' && untouched(d) ? ' (none of its modules changed: the names it shares with other chunks did)' : '';
        lines.push(`  ${signed(d.by / 1000, digits).padStart(8)}  ${d.name}${d.in === undefined ? '' : ` (${d.in})`}: ${then}${why}`);
      }
      if (list.length > shown.length) lines.push(`    … and ${list.length - shown.length} more (--all)`);
    }
  }
  return lines;
}

/** The limits of gate 53: the app's budgets (53.bundle, and what 53.bundle.room holds). */
export function gateLimits() {
  return limits(readFileSync(path.join(GATES.app.dir, 'gate.sh'), 'utf8'), GATES.app.name);
}

/** The limits of gate 52: the packages' budgets and the page's WebAssembly (52.bundle). */
export function packageLimits() {
  return limits(readFileSync(path.join(GATES.packages.dir, 'gate.sh'), 'utf8'), GATES.packages.name);
}

/** Every bundle budget a merge holds: the app's, then the packages'. */
export function everyLimit() {
  return [...gateLimits(), ...packageLimits()];
}

/** A gate's sizes: its bundle.sh on `root`. Its stderr (its errors, and the line that names
 * this tool in the check's log) is printed only when it fails. */
function bundleSh(gate, root) {
  let printed;
  try {
    printed = execFileSync('bash', [path.join(gate.dir, 'bundle.sh')], {
      env: { ...process.env, REPO_ROOT: root },
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch (e) {
    process.stderr.write(e.stderr ?? '');
    throw new Error(`${gate.name} bundle.sh failed (exit ${e.status ?? e.signal}), above`);
  }
  return JSON.parse(printed);
}

/** The app's sizes as 53.bundle reads them: gate 53's bundle.sh on `root`'s web/dist/app. */
export function measure(root = ROOT) {
  return bundleSh(GATES.app, root);
}

/** The packages' sizes as 52.bundle reads them: gate 52's bundle.sh on `root`'s
 * web/packages/{client,elements}/dist, and web/dist/app's client assets. */
export function measurePackages(root = ROOT) {
  return bundleSh(GATES.packages, root);
}

const outputsOf = (built) => (Array.isArray(built) ? built : [built]).flatMap((o) => o.output);

/** What a build is made of: { sizes, parts, copies }, as `report` and `changes` take them, every
 * module by its short id. `web` is the tree whose sources are built again in memory (this
 * checkout's web/, or another commit's in a scratch); `root` holds what was measured: its
 * web/dist/app and its web/packages/{client,elements}/dist, which must be that build. */
export async function analyse({ web = WEB, root = ROOT } = {}) {
  web = realpathSync(web);
  const sizes = { ...measure(root), ...measurePackages(root) };

  const { build } = await import('vite');
  // A package's dist file, built again in memory from `web`'s sources (its chunk), by its name. The
  // packages' entries are all read below (their budgets), so their builds start now, beside the
  // app's: most of what a build does is the bundler's, on threads of its own.
  const { ENTRIES, bundle } = await import(pathToFileURL(path.join(web, 'scripts', 'build-package.mjs')).href);
  const entries = new Map();
  const bundled = (which, file) => {
    const entry = ENTRIES[which]?.find((e) => e[1] === file);
    if (entry === undefined) return undefined;
    const name = `packages/${which}/dist/${file}`;
    if (!entries.has(name)) {
      const chunk = bundle(which, ...entry, { write: false }).then((b) => outputsOf(b).find((o) => o.type === 'chunk' && o.fileName === file));
      // Its failure is thrown where it is read; until then it isn't an unhandled rejection, which
      // would end the process with the app's build still running.
      chunk.catch(() => {});
      entries.set(name, chunk);
    }
    return entries.get(name);
  };
  for (const which of ['client', 'elements']) for (const [, file] of ENTRIES[which]) bundled(which, file);
  // From `web`, where `npm run build` runs: since Vite 8.4 the bundler's hash of a chunk's name
  // reads its modules' paths from the working directory, so the same sources built from the
  // checkout's root are the same bytes under other names, which the build on the disk hasn't.
  const from = process.cwd();
  process.chdir(web);
  let built;
  try {
    built = await build({
      configFile: path.join(web, 'vite.app.config.ts'),
      logLevel: 'silent',
      build: { write: false },
    });
  } finally {
    process.chdir(from);
  }
  const outputs = outputsOf(built);
  const chunks = new Map(outputs.filter((o) => o.type === 'chunk').map((c) => [c.fileName, c]));
  const html = outputs.find((o) => o.type === 'asset' && o.fileName === 'index.html');
  if (html === undefined) throw new Error("the app's build has no index.html");
  const builtHtml = typeof html.source === 'string' ? html.source : new TextDecoder().decode(html.source);
  const files = entryChunks(chunks, htmlRoots(builtHtml));
  const dist = path.join(root, 'web', 'dist', 'app');
  // What bundle.sh counts: assets/*.js and assets/*.css, not the client's (assets/client-HASH/).
  const counted = (ext) => outputs.map((o) => o.fileName).filter((f) => path.dirname(f) === 'assets' && f.endsWith(ext)).sort();
  const onDisk = (ext) => readdirSync(path.join(dist, 'assets')).filter((f) => f.endsWith(ext)).map((f) => `assets/${f}`).sort();
  const stale = [
    ...staleness(readFileSync(path.join(dist, 'index.html'), 'utf8'), builtHtml, files, (f) => existsSync(path.join(dist, f))),
    ...staleAssets(counted('.js'), onDisk('.js')),
    ...staleAssets(counted('.css'), onDisk('.css')),
  ];
  if (stale.length > 0) throw new Error(`${dist} isn't the app's build as it is now (${[...new Set(stale)].join('; ')}): run just bundle-size again`);

  // A package's dist file's chunk, which must be each copy of the file on the disk (else its
  // sources aren't what was measured, or what the app carries).
  const entryOf = async (which, file, ...onDisks) => {
    const building = bundled(which, file);
    if (building === undefined) return undefined;
    const chunk = await building;
    for (const disk of onDisks) {
      if (chunk === undefined || !existsSync(disk) || chunk.code !== readFileSync(disk, 'utf8')) {
        throw new Error(`${disk} isn't its package's build as it is now: run just web-build`);
      }
    }
    return chunk;
  };
  const dists = new Map();
  for (const id of [...chunks.values()].flatMap((c) => Object.keys(c.modules))) {
    const [which, file] = distFile(id) ?? [];
    const chunk = which === undefined ? undefined : await entryOf(which, file, id.replace(/\?.*$/, ''));
    if (chunk !== undefined) dists.set(id, chunk.modules);
  }

  const bySize = (a, b) => b.saves - a.saves || b.alone - a.alone;
  const modulesIn = async (names) =>
    (await Promise.all(names.map(async (file) => (await modulesOf(chunks.get(file), dists, web)).map((m) => ({ ...m, chunk: path.basename(file) }))))).flat().sort(bySize);
  const sized = (names) => names.map((file) => ({ file, gzip: gzipped(path.join(dist, file)) }));
  const largest = (list) => list.sort((a, b) => b.gzip - a.gzip || a.file.localeCompare(b.file));
  const js = await modulesIn(counted('.js').filter((f) => chunks.has(f)));
  // A style sheet is made from the CSS files of the chunk that loads it: each one's source, since
  // the bundle keeps no module's share of a sheet.
  const sheets = [...chunks.values()].filter((c) => (c.viteMetadata?.importedCss?.size ?? 0) > 0);
  const css = (
    await Promise.all(
      sheets.map(async (c) => {
        const sources = Object.keys(c.modules).filter((id) => /\.css$/.test(id.replace(/\?.*$/, '')));
        const sheet = { modules: Object.fromEntries(sources.map((id) => [id, { code: readFileSync(id.replace(/\?.*$/, ''), 'utf8'), renderedLength: 0 }])) };
        return (await modulesOf(sheet)).map((m) => ({ ...m, chunk: [...c.viteMetadata.importedCss].map((f) => path.basename(f)).join(', ') }));
      }),
    )
  )
    .flat()
    .sort(bySize);
  // A package's budget counts its dist/*.js (gate 52's bundle.sh), each an entry of its build.
  const packagePart = async (which) => {
    const dir = path.join(root, 'web', 'packages', which, 'dist');
    const names = (list) => list.map((f) => `packages/${which}/dist/${f}`).sort();
    const stale = staleAssets(names(ENTRIES[which].map((e) => e[1])), names(readdirSync(dir).filter((f) => f.endsWith('.js'))));
    if (stale.length > 0) throw new Error(`${dir} isn't the package's build as it is now (${stale.join('; ')}): run just web-build`);
    const part = { files: [], modules: [] };
    for (const [, file] of ENTRIES[which]) {
      const chunk = await entryOf(which, file, path.join(dir, file));
      part.files.push({ file: `packages/${which}/dist/${file}`, gzip: gzipped(path.join(dir, file)) });
      part.modules.push(...(await modulesOf(chunk, undefined, web)).map((m) => ({ ...m, chunk: file })));
    }
    return { files: largest(part.files), modules: part.modules.sort(bySize) };
  };
  // The WebAssembly a budget counts: files alone.
  const wasm = (dir, prefix) => ({
    files: largest(readdirSync(dir).filter((f) => f.endsWith('.wasm')).map((f) => ({ file: `${prefix}/${f}`, gzip: gzipped(path.join(dir, f)) }))),
    modules: [],
  });
  const clientAssets = readdirSync(path.join(dist, 'assets')).filter((f) => f.startsWith('client-'));
  const parts = {
    app_entry_js_kb: { files: sized(files), modules: await modulesIn(files) },
    app_js_kb: { files: largest(sized(counted('.js'))), modules: js },
    app_css_kb: { files: largest(sized(counted('.css'))), modules: css },
    client_js_kb: await packagePart('client'),
    client_wasm_kb: wasm(path.join(root, 'web', 'packages', 'client', 'dist'), 'packages/client/dist'),
    elements_js_kb: await packagePart('elements'),
    page_wasm_kb: { files: largest(clientAssets.flatMap((d) => wasm(path.join(dist, 'assets', d), `assets/${d}`).files)), modules: [] },
  };
  const via = (m) => (m.via === undefined ? {} : { via: shortId(m.via, web) });
  const short = (m) => ({ ...m, id: shortId(m.id, web), ...via(m) });
  return {
    sizes,
    parts: Object.fromEntries(Object.entries(parts).map(([field, p]) => [field, { files: p.files, modules: p.modules.map(short) }])),
    copies: twice(js).map((c) => ({ ...c, id: shortId(c.id, web), copies: c.copies.map((x) => ({ ...x, ...via(x) })) })),
  };
}

const git = (...args) => execFileSync('git', ['-C', ROOT, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();

/** The commit a change is compared with: the merge base of HEAD and `rev` (what the change started
 * from), or `rev` itself when they share no history: { commit, name }. */
export function since(rev) {
  let commit;
  try {
    commit = git('rev-parse', '--verify', '-q', `${rev}^{commit}`);
  } catch {
    throw new Error(`--against ${rev}: this repository has no such commit`);
  }
  let base = commit;
  try {
    base = git('merge-base', 'HEAD', commit);
  } catch {
    // No history in common: `rev` as it is.
  }
  return { commit: base, name: base === commit ? `${rev} (${base.slice(0, 8)})` : `${base.slice(0, 8)} (the merge base of HEAD and ${rev})` };
}

/** Whether this checkout's web/ (what a build reads of it: not its tests) is `commit`'s, with
 * nothing uncommitted. */
function sameWeb(commit) {
  const built = ['web', ':(exclude)web/tests'];
  try {
    git('diff', '--quiet', commit, '--', ...built);
  } catch {
    return false;
  }
  return git('status', '--porcelain', '--', ...built) === '';
}

/** What `commit`'s web/ is made of (`analyse`'s answer): exported to `scratch` and built there, as
 * 53.bundle.room builds main's. */
async function analyseCommit(commit, scratch) {
  const { measureCommit, Unmeasured } = await import('./bundle-room.mjs');
  try {
    measureCommit(ROOT, commit, scratch);
  } catch (e) {
    if (e instanceof Unmeasured) throw new Error(`${commit.slice(0, 8)} can't be built here, so there is nothing to compare with: ${e.message}`);
    throw e;
  }
  return await analyse({ web: path.join(scratch, 'web'), root: scratch });
}

const USAGE = 'usage: just bundle-size [--all] [--json] [--against REV]';

/** The words as typed: { all, json, against? }. Throws on a word it doesn't know. */
export function options(args) {
  const found = { all: false, json: false };
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === '--all') found.all = true;
    else if (arg === '--json') found.json = true;
    else if (arg === '--against' && args[i + 1] !== undefined && !args[i + 1].startsWith('-')) found.against = args[++i];
    else if (arg.startsWith('--against=') && arg.length > '--against='.length) found.against = arg.slice('--against='.length);
    else throw Object.assign(new Error(arg === '--against' ? `--against needs a revision (--against origin/main)\n${USAGE}` : `${arg}?\n${USAGE}`), { usage: true });
  }
  return found;
}

/** `just bundle-size`: prints, and returns the exit code. `budget` is the gates' limits. */
export async function main(args, { budget = everyLimit() } = {}) {
  const { all, json, against } = options(args);
  const root = process.env.BUNDLE_SIZE_ROOT ? path.resolve(process.env.BUNDLE_SIZE_ROOT) : ROOT;
  // Before anything is built: a revision that isn't one is said at once.
  const from = against === undefined ? undefined : since(against);
  const { sizes, parts, copies } = await analyse({ web: WEB, root });

  let changed;
  if (from !== undefined) {
    // The recipe's own directory, which it removes; without one, a scratch of this run's (in the
    // check's own, $GATE_TMP, when a gate runs this).
    const scratch = process.env.BUNDLE_SIZE_ROOT ? path.join(root, 'against') : mkdtempSync(path.join(process.env.GATE_TMP || os.tmpdir(), 'salsa-bundle-size-'));
    try {
      // A checkout whose web/ is that commit's has its build: nothing to build, and nothing differs.
      const before = sameWeb(from.commit) ? { sizes, parts } : await analyseCommit(from.commit, scratch);
      changed = { ...from, rev: against, budgets: changes(before, { sizes, parts }, budget) };
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  }

  const { lines, ok } = report({ sizes, budget, parts: changed === undefined ? parts : {}, copies, all });
  if (changed !== undefined) lines.push('', ...changeLines(changed.budgets, { name: changed.name, all }));
  if (json) {
    const near = budget.filter((b) => roomOf(sizes[b.field], b.limit).near).map((b) => b.key);
    console.log(
      JSON.stringify(
        { sizes, budget, near, entry: parts.app_entry_js_kb.files, modules: parts.app_entry_js_kb.modules, parts, twice: copies, ...(changed === undefined ? {} : { against: changed }), ok },
        null,
        2,
      ),
    );
  } else {
    console.log(lines.join('\n'));
  }
  return ok ? 0 : 1;
}

/** The command: `main`'s answer is the process's exit code; an error is 1, a word it doesn't know 2. */
export function cli(args, options) {
  // The exit code, not process.exit: that ends the process before a pipe has taken all of stdout,
  // and cut the --json, once it passed 64 kB, at 65,536 bytes (53.bundle.once read it unfinished).
  return main(args, options).then(
    (code) => {
      process.exitCode = code;
    },
    (e) => {
      console.error(`just bundle-size: ${e instanceof Error ? e.message : e}`);
      process.exitCode = e?.usage ? 2 : 1;
    },
  );
}

// Not awaited: bundle-room.mjs, which --against loads, imports this module, and waits for it to end.
if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === import.meta.filename) cli(process.argv.slice(2));
