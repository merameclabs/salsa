// 53.bundle.room and 52.bundle.room: a change that takes one of the bundles' budgets under 2% of
// room is told before it merges, and by what it uses.
//
//   node web/scripts/bundle-room.mjs             the app's budgets (gate 53's line `bundle.room`)
//   node web/scripts/bundle-room.mjs --packages  the packages' and the page's WebAssembly (gate 52's
//                                                line `bundle.room`)
//   node web/scripts/bundle-room.mjs --self      this checkout's web/ measured the way main's
//                                                is: the sizes 53.bundle and 52.bundle read,
//                                                to the byte (bundle-room.self)
//
// 53.bundle fails at a limit, and says nothing before: main stood at 199.4 of app_js_kb's
// 200 kB after two changes merged side by side, each with room when it was checked, and the next
// change's merge of main turned it red. Room has to be made by a change of its own, before
// the change that needs it. 52.bundle is the same: @salsa/elements' two files stood 3 bytes under
// elements_js_kb's 36 kB with nothing said. Each gate has its line, which runs wherever its budget
// does: a change to @salsa/client's terminal reaches 52.bundle and not gate 53. So, with the limits
// (the gate's, the project's) and the sizes its bundle.sh reads (web/dist/app; the packages' dist/), as `just bundle-size` shows them:
//
// 1. No budget is NEAR (under 2% of its limit left, bundle-size.mjs's NEAR): it passes. This is the
//    usual run, and costs bundle.sh.
// 2. A NEAR budget that someone has said they will make room in is theirs: it passes. That is a
//    line of web/bundle-room.txt, `WHO makes-room: KEY[, KEY…]` (`#1234 makes-room: app_js_kb`: WHO
//    is one word, an issue's number by habit). The change that makes the room takes its line out,
//    and is then held to it: it fails while it leaves a budget of that line NEAR, whatever main
//    had, and whoever else has a line for it. Its room is the measure of it done, on what
//    merges (a change that merged meanwhile under its promise is its to answer).
// 3. Otherwise main is measured: `git merge-base` of HEAD and main, its web/
//    exported to the check's scratch and built there with this checkout's node_modules and codecs
//    (the build's steps are its own package.json's, less the codecs', which cargo builds), a few
//    seconds. A budget that was NEAR there already isn't this change's doing: it passes, and says so.
//    One that had room fails the check, with the bytes the change uses and what to do: make the room
//    in this change, or add the line that says who will (step 2) and commit it with the work.
//
// What can't be measured counts as having had room: a main with another package-lock.json (its
// dependencies aren't installed) or one whose build fails here. The line says which, and step 2 is
// still the way through.

import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, rmSync, symlinkSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { everyLimit, gateLimits, measure, measurePackages, NEAR, packageLimits, roomLine, roomOf } from './bundle-size.mjs';

const WEB = path.join(import.meta.dirname, '..');
const ROOT = path.join(WEB, '..');
/** Who has said they will make room in which budgets: lines `WHO makes-room: KEY[, KEY…]`. */
export const ROOMS = path.join('web', 'bundle-room.txt');
const PERCENT = NEAR * 100;

/** The budgets a run holds, each gate's: its `bundle` line, its limits and its bundle.sh. */
export const GATES = {
  app: { line: '53.bundle', limits: gateLimits, measure },
  packages: { line: '52.bundle', limits: packageLimits, measure: measurePackages },
};

/** Both gates' sizes on `root`, for `--self`. */
const measureBoth = (root) => ({ ...measure(root), ...measurePackages(root) });

/** What ROOMS' text says, [{ id, makes }]: each WHO, in the file's order, and the budgets of its
 * lines `WHO makes-room: KEY[, KEY…]`. Any other line (a comment, a blank one) says nothing. */
export function makesRoom(text) {
  const by = new Map();
  for (const m of text.matchAll(/^[ \t]*(\S+)[ \t]+makes-room:[ \t]*(.+)$/gim)) {
    if (m[1] === '#') continue;
    const keys = m[2].split(/[\s,]+/).map((k) => k.replace(/[`.;]/g, '')).filter((k) => k !== '');
    by.set(m[1], [...new Set([...(by.get(m[1]) ?? []), ...keys])]);
  }
  return [...by].map(([id, makes]) => ({ id, makes })).filter((item) => item.makes.length > 0);
}

/** Who says they make room, [{ id, makes }]: ROOMS as this checkout has it. */
export function roomItems(root) {
  const file = path.join(root, ROOMS);
  return existsSync(file) ? makesRoom(readFileSync(file, 'utf8')) : [];
}

const pct = (share) => `${(share * 100).toFixed(1)}%`;

/** What the check says: { ok, lines }.
 * - `budget`, `sizes`: the gate's limits and bundle.sh's answer for this checkout; `line`, the
 *   gate's line that fails at a limit (`53.bundle`);
 * - `items`: `roomItems`' answer; `own`, the budgets this change makes room in (the `makes-room`
 *   lines it takes out of ROOMS), each of which fails while NEAR;
 * - `mainLine()`: main's { name, sizes }, or { name, unmeasured: why }. It is called only
 *   when a NEAR budget has no line, since it costs a build. */
export function verdict({ budget, sizes, items, mainLine, line = GATES.app.line, own = [] }) {
  const lines = [];
  const open = [];
  const promised = [];
  for (const b of budget) {
    const size = sizes[b.field];
    if (typeof size !== 'number') throw new Error(`bundle.sh printed no ${b.field}`);
    const now = roomOf(size, b.limit);
    if (!now.near) continue;
    if (own.includes(b.key)) {
      promised.push(b);
      lines.push(
        roomLine(b, size),
        `  FAIL: this is the change that makes room in ${b.key} (it takes a line \`makes-room: ${b.key}\` out of ${ROOMS}), and it leaves ${now.over ? `${(-now.room).toFixed(3)} ${b.unit} over its limit` : `${now.room.toFixed(3)} ${b.unit} of room (${pct(now.share)})`}, under ${PERCENT}%: make the room here (\`just bundle-size\` lists what it counts, largest first).`,
      );
      continue;
    }
    const makers = items.filter((item) => item.makes.includes(b.key));
    if (makers.length > 0) {
      lines.push(roomLine(b, size), `  ok: ${makers.map((m) => m.id).join(', ')} make${makers.length === 1 ? 's' : ''} the room (${ROOMS}, \`makes-room: ${b.key}\`)`);
    } else {
      open.push(b);
    }
  }
  if (open.length === 0) {
    if (promised.length > 0) return { ok: false, lines };
    if (lines.length === 0) {
      lines.push(`ok: every budget has ${PERCENT}% of its limit or more left (${budget.map((b) => `${b.key} ${pct(roomOf(sizes[b.field], b.limit).share)}`).join(', ')})`);
    }
    return { ok: true, lines };
  }
  const main = mainLine();
  const failed = [];
  for (const b of open) {
    const size = sizes[b.field];
    const now = roomOf(size, b.limit);
    const left = now.over ? `${b.key} ${(-now.room).toFixed(3)} ${b.unit} over its limit` : `${b.key} with ${now.room.toFixed(3)} ${b.unit} of room (${pct(now.share)} of ${b.limit} ${b.unit})`;
    lines.push(roomLine(b, size));
    if (main.sizes === undefined) {
      failed.push(b);
      lines.push(
        `  FAIL: this change leaves ${left}, under ${PERCENT}%. What main (${main.name}) had couldn't be measured, so it counts as having had room: ${main.unmeasured}`,
      );
      continue;
    }
    const then = roomOf(main.sizes[b.field], b.limit);
    const uses = size - main.sizes[b.field];
    const used = `${uses < 0 ? 'gives back' : 'uses'} ${Math.abs(uses).toFixed(3)} ${b.unit}`;
    if (then.near) {
      lines.push(
        `  ok: it was NEAR on main already (${main.name}: ${then.room.toFixed(3)} ${b.unit} of room), and this change ${used}. No line of ${ROOMS} makes room in it (\`makes-room: ${b.key}\`).`,
      );
    } else {
      failed.push(b);
      lines.push(
        `  FAIL: this change leaves ${left}, under ${PERCENT}%: main (${main.name}) had ${then.room.toFixed(3)} ${b.unit} (${pct(then.share)}), and this change ${used}.`,
      );
    }
  }
  if (failed.length === 0) return { ok: promised.length === 0, lines };
  const keys = failed.map((b) => b.key).join(', ');
  lines.push(
    '',
    `The next change to what ${keys} count${failed.length === 1 ? 's' : ''} may not fit, and would be the one that ${line} fails. So, before this one merges:`,
    `- make the room in it: \`just bundle-size\` lists what ${keys} count${failed.length === 1 ? 's' : ''}, largest first, and each module that is in two chunks;`,
    `- or say who will, and commit that with your work: open an issue ("Make room in ${keys}: …what to move or drop, from just bundle-size…") and add its line to ${ROOMS}, which names the budget${failed.length === 1 ? '' : 's'}:`,
    `    #ISSUE makes-room: ${keys}`,
    `  The change that makes the room takes the line out, and is held to ${PERCENT}% of room or more.`,
    `The limits are the project's (${line}'s, in its gate): don't raise one to pass.`,
  );
  return { ok: false, lines };
}

const git = (root, ...args) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1 << 28 });
const gitOk = (root, ...args) => {
  try {
    git(root, ...args);
    return true;
  } catch {
    return false;
  }
};

/** The budgets this change makes room in: those of the lines it takes out of ROOMS (a WHO and a
 * budget that main's file has, at the merge base, and this checkout's hasn't). None when
 * there is no main to compare with, or no such file there. */
export function ownRoom(root) {
  let then;
  try {
    then = makesRoom(git(root, 'show', `${mergeBase(root)}:${ROOMS.split(path.sep).join('/')}`));
  } catch {
    return [];
  }
  const now = new Set(roomItems(root).flatMap((item) => item.makes.map((key) => `${item.id} ${key}`)));
  return [...new Set(then.flatMap((item) => item.makes.filter((key) => !now.has(`${item.id} ${key}`))))];
}

/** The commit this change is measured against: the merge base of HEAD and main
 * (`origin/main`, or the local `main`). */
function mergeBase(root) {
  const branch = 'main';
  const ref = [`origin/${branch}`, branch].find((r) => gitOk(root, 'rev-parse', '--verify', '-q', `${r}^{commit}`));
  if (ref === undefined) throw new Error(`this checkout has no ${branch} or origin/${branch}`);
  return git(root, 'merge-base', 'HEAD', ref).trim();
}

/** Thrown when a web/ can't be built in the scratch: what main had isn't known. */
export class Unmeasured extends Error {}

/** What a build of web/ reads: web/ itself, and with its browser tests the tools and the checks,
 * whose words keep a class's name long in the app's build (scripts/short-classes.ts). */
const BUILT = ['web', 'tools', 'checks'];

/** Builds the web/ that `into` holds, as `root`'s own build is made, and returns its sizes
 * (`sizes(into)`: a gate's bundle.sh's answer, the app's unless said). `into`/web has the sources;
 * the dependencies and the codecs are `root`'s. */
function buildIn(root, into, sizes = measure) {
  const web = path.join(into, 'web');
  const lock = (dir) => readFileSync(path.join(dir, 'web', 'package-lock.json'), 'utf8');
  if (lock(into) !== lock(root)) throw new Unmeasured("its web/package-lock.json isn't this checkout's, and its dependencies aren't installed here");
  // node_modules: every package is this checkout's, by a link. A workspace's own link
  // (@salsa/client -> ../../packages/client) is made again as it is, so it names the scratch's.
  const link = (from, to) => {
    const target = lstatSync(from).isSymbolicLink() ? readlinkSync(from) : null;
    symlinkSync(target !== null && !path.isAbsolute(target) ? target : from, to);
  };
  const modules = path.join(root, 'web', 'node_modules');
  mkdirSync(path.join(web, 'node_modules'));
  for (const name of readdirSync(modules)) {
    if (!name.startsWith('@')) {
      link(path.join(modules, name), path.join(web, 'node_modules', name));
      continue;
    }
    mkdirSync(path.join(web, 'node_modules', name));
    for (const inner of readdirSync(path.join(modules, name))) link(path.join(modules, name, inner), path.join(web, 'node_modules', name, inner));
  }
  // The WASM codecs and their glue are cargo's to build (`npm run codecs`), and not web/'s own.
  const codecs = path.join('web', 'packages', 'client', 'src', 'display', 'codecs');
  if (!existsSync(path.join(root, codecs))) throw new Unmeasured(`this checkout has no ${codecs} (just web-build makes it)`);
  cpSync(path.join(root, codecs), path.join(into, codecs), { recursive: true });
  const steps = JSON.parse(readFileSync(path.join(web, 'package.json'), 'utf8')).scripts.build.split('&&').map((s) => s.trim());
  for (const step of steps.filter((s) => s !== 'npm run codecs')) {
    try {
      execFileSync('bash', ['-c', step], {
        cwd: web,
        env: { ...process.env, PATH: `${path.join(web, 'node_modules', '.bin')}${path.delimiter}${process.env.PATH}` },
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'pipe'],
        maxBuffer: 1 << 26,
      });
    } catch (e) {
      const said = `${e.stdout ?? ''}${e.stderr ?? ''}`.trim().split('\n').slice(-12).join('\n  ');
      throw new Unmeasured(`its build failed in ${web}, at \`${step}\` (exit ${e.status ?? e.signal}):\n  ${said}`);
    }
  }
  return sizes(into);
}

/** The sizes of `commit`'s web/, built in `scratch` (`sizes`: as buildIn's). */
export function measureCommit(root, commit, scratch, { sizes } = {}) {
  mkdirSync(scratch, { recursive: true });
  const tar = path.join(scratch, 'web.tar');
  git(root, 'archive', '--format=tar', '-o', tar, commit, '--', ...BUILT);
  execFileSync('tar', ['-xf', tar, '-C', scratch]);
  rmSync(tar);
  return buildIn(root, scratch, sizes);
}

/** The sizes of this checkout's own web/ (its files as they are, tracked or new), built in `scratch`.
 * `change(scratch)` edits the copy before it is built: a change to measure without making it
 * (checks/bundle-room/against.mjs adds a module). `sizes`: as buildIn's. */
export function measureWorking(root, scratch, change = () => {}, { sizes } = {}) {
  for (const file of git(root, 'ls-files', '-co', '--exclude-standard', '-z', '--', ...BUILT).split('\0')) {
    if (file === '' || !existsSync(path.join(root, file))) continue;
    mkdirSync(path.join(scratch, path.dirname(file)), { recursive: true });
    cpSync(path.join(root, file), path.join(scratch, file));
  }
  change(scratch);
  return buildIn(root, scratch, sizes);
}

/** A scratch directory (the check's own, $GATE_TMP, when a gate runs this), and how to drop it. */
function scratchDir() {
  const gate = process.env.GATE_TMP;
  if (gate) mkdirSync(gate, { recursive: true });
  const dir = mkdtempSync(path.join(gate || os.tmpdir(), 'bundle-room-'));
  // A gate's scratch is kept when its line fails, and deleted when it passes (gate-line.sh).
  return { dir, drop: () => (gate ? undefined : rmSync(dir, { recursive: true, force: true })) };
}

/** The check on the checkout `root`: { ok, lines }. `gate` is one of GATES, and `budget` its limits. */
export function check(root = ROOT, { gate = GATES.app, budget = gate.limits() } = {}) {
  const sizes = gate.measure(root);
  const scratch = scratchDir();
  try {
    const mainLine = () => {
      const base = mergeBase(root);
      const name = base.slice(0, 8);
      // A checkout whose web/ is main's has its sizes.
      if (gitOk(root, 'diff', '--quiet', base, '--', ...BUILT) && git(root, 'status', '--porcelain', '--', ...BUILT).trim() === '') return { name, sizes };
      try {
        return { name, sizes: measureCommit(root, base, path.join(scratch.dir, 'main'), { sizes: gate.measure }) };
      } catch (e) {
        if (e instanceof Unmeasured) return { name, unmeasured: e.message };
        throw e;
      }
    };
    return verdict({ budget, sizes, items: roomItems(root), mainLine, line: gate.line, own: ownRoom(root) });
  } finally {
    scratch.drop();
  }
}

/** `--self`: `root`'s web/ as it is, built the way main's is, has the sizes both gates read
 * from its build (web/dist/app, the packages' dist/). */
export function self(root = ROOT, { budget = everyLimit() } = {}) {
  const sizes = measureBoth(root);
  const scratch = scratchDir();
  try {
    const again = measureWorking(root, path.join(scratch.dir, 'self'), undefined, { sizes: measureBoth });
    const differ = budget.filter((b) => again[b.field] !== sizes[b.field]);
    if (differ.length === 0) {
      return { ok: true, lines: [`ok: this checkout's web/, built as main's is, has its build's sizes (${budget.map((b) => `${b.key} ${sizes[b.field]}`).join(', ')})`] };
    }
    return {
      ok: false,
      lines: [
        ...differ.map((b) => `FAIL: ${b.key}: this checkout's build has ${sizes[b.field]} ${b.unit}, and its web/ built as main's is has ${again[b.field]}`),
        'Either the build is stale (just web-build), or bundle-room.mjs no longer builds what `npm run build` does.',
      ],
    };
  } finally {
    scratch.drop();
  }
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === import.meta.filename) {
  try {
    const { ok, lines } = process.argv.includes('--self') ? self() : check(ROOT, { gate: process.argv.includes('--packages') ? GATES.packages : GATES.app });
    console.log(lines.join('\n'));
    process.exit(ok ? 0 : 1);
  } catch (e) {
    console.error(`bundle-room: ${e instanceof Error ? e.message : e}`);
    process.exit(1);
  }
}
