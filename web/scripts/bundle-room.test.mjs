// bundle-room.mjs (53.bundle.room, 52.bundle.room), run by checks/bundle-room/gate.sh's unit: what it decides, and
// the whole check on a small repository of its own, whose "app" is a file of a size its source names.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { gzipSync } from 'node:zlib';

import { check, GATES, makesRoom, measureCommit, measureWorking, roomItems, self, Unmeasured, verdict } from './bundle-room.mjs';

const BUDGET = [
  { key: 'app_entry_js_kb', field: 'app_entry_js_kb', limit: 60, unit: 'kB' },
  { key: 'app_js_kb', field: 'app_js_kb', limit: 200, unit: 'kB' },
];
const never = () => {
  throw new Error('main was measured, and needn\'t have been');
};

test('a line of the file makes room in the budgets it names, for who it names', () => {
  assert.deepEqual(makesRoom('# Who makes room.\n\n#12 makes-room: app_js_kb\n'), [{ id: '#12', makes: ['app_js_kb'] }]);
  assert.deepEqual(makesRoom('  #12 Makes-Room: `app_js_kb`, app_entry_js_kb.\n\n#12 makes-room: app_css_kb\nthe-lists makes-room: app_css_kb'), [
    { id: '#12', makes: ['app_js_kb', 'app_entry_js_kb', 'app_css_kb'] },
    { id: 'the-lists', makes: ['app_css_kb'] },
  ]);
  assert.deepEqual(makesRoom('#12 makes-room: app_js_kb\n#12 makes-room: app_js_kb'), [{ id: '#12', makes: ['app_js_kb'] }]);
  assert.deepEqual(makesRoom('# A line `WHO makes-room: KEY` says who: the word before it, and the budgets after it.'), [], 'only a line of its own');
  assert.deepEqual(makesRoom('makes-room: app_js_kb\n# makes-room: app_js_kb'), [], 'a line that names no one');
  assert.deepEqual(makesRoom('This makes room in app_js_kb.'), []);
});

test('with every budget at 2% or more, it passes without main or the file', () => {
  const { ok, lines } = verdict({ budget: BUDGET, sizes: { app_entry_js_kb: 56.203, app_js_kb: 196 }, items: [], mainLine: never });
  assert.equal(ok, true);
  assert.deepEqual(lines, ['ok: every budget has 2% of its limit or more left (app_entry_js_kb 6.3%, app_js_kb 2.0%)']);
  assert.throws(() => verdict({ budget: BUDGET, sizes: { app_js_kb: 1 }, items: [], mainLine: never }), /printed no app_entry_js_kb/);
});

test('a change that takes a budget under 2% is told, with the bytes it uses and what to do', () => {
  const { ok, lines } = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 56.203, app_js_kb: 196.8 },
    items: [{ id: 'other', makes: ['app_css_kb'] }],
    mainLine: () => ({ name: 'f617e773', sizes: { app_entry_js_kb: 56.203, app_js_kb: 194.8 } }),
  });
  assert.equal(ok, false);
  assert.match(lines[0], /^app_js_kb +196\.800 kB of 200 kB: 3\.200 kB of room NEAR \(1\.6% of the limit, under 2%\)$/, "just bundle-size's line");
  assert.equal(
    lines[1],
    '  FAIL: this change leaves app_js_kb with 3.200 kB of room (1.6% of 200 kB), under 2%: main (f617e773) had 5.200 kB (2.6%), and this change uses 2.000 kB.',
  );
  const rest = lines.slice(2).join('\n');
  assert.match(rest, /make the room in it: `just bundle-size` lists what app_js_kb counts/);
  assert.match(rest, /open an issue \("Make room in app_js_kb: …[^"]*"\) and add its line to web\/bundle-room\.txt, which names the budget:\n {4}#ISSUE makes-room: app_js_kb\n/);
  assert.match(rest, /The limits are the project's/);
});

test('a budget that was under 2% on main already is not this change\'s', () => {
  const { ok, lines } = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 56.203, app_js_kb: 197.5 },
    items: [],
    mainLine: () => ({ name: 'f617e773', sizes: { app_entry_js_kb: 56.203, app_js_kb: 196.156 } }),
  });
  assert.equal(ok, true);
  assert.equal(lines.length, 2);
  assert.equal(
    lines[1],
    '  ok: it was NEAR on main already (f617e773: 3.844 kB of room), and this change uses 1.344 kB. No line of web/bundle-room.txt makes room in it (`makes-room: app_js_kb`).',
  );
  const less = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 56.203, app_js_kb: 196.1 },
    items: [],
    mainLine: () => ({ name: 'f617e773', sizes: { app_entry_js_kb: 56.203, app_js_kb: 199.4 } }),
  });
  assert.equal(less.ok, true);
  assert.match(less.lines[1], /this change gives back 3\.300 kB\./);
});

test('a line that says who makes the room answers for the budget, and main is not measured', () => {
  const { ok, lines } = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 59.5, app_js_kb: 196.9 },
    items: [
      { id: 'room-in-the-app', makes: ['app_js_kb', 'app_entry_js_kb'] },
      { id: 'the-entry-s-messages', makes: ['app_entry_js_kb'] },
    ],
    mainLine: never,
  });
  assert.equal(ok, true);
  assert.equal(lines[1], '  ok: room-in-the-app, the-entry-s-messages make the room (web/bundle-room.txt, `makes-room: app_entry_js_kb`)');
  assert.equal(lines[3], '  ok: room-in-the-app makes the room (web/bundle-room.txt, `makes-room: app_js_kb`)');
});

test('the change that makes room in a budget fails while it leaves it under 2%, whatever main had', () => {
  // Such a change's branch had 5.1 kB of app_js_kb's room, and a change that merged meanwhile under
  // its promise took 1.7 kB of it; on what would merge it was NEAR, as main was, which let any other
  // change through.
  const { ok, lines } = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 56.203, app_js_kb: 196.603 },
    items: [{ id: 'another-room-item', makes: ['app_js_kb'] }],
    mainLine: never,
    own: ['app_js_kb'],
  });
  assert.equal(ok, false);
  assert.match(lines[0], /^app_js_kb +196\.603 kB of 200 kB: 3\.397 kB of room NEAR/);
  assert.equal(
    lines[1],
    '  FAIL: this is the change that makes room in app_js_kb (it takes a line `makes-room: app_js_kb` out of web/bundle-room.txt), and it leaves 3.397 kB of room (1.7%), under 2%: make the room here (`just bundle-size` lists what it counts, largest first).',
  );
  // With its room made it passes; a budget it doesn't name is judged as any change's.
  assert.equal(verdict({ budget: BUDGET, sizes: { app_entry_js_kb: 56.203, app_js_kb: 194.5 }, items: [], mainLine: never, own: ['app_js_kb'] }).ok, true);
  const other = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 59.5, app_js_kb: 194.5 },
    items: [],
    mainLine: () => ({ name: 'f617e773', sizes: { app_entry_js_kb: 59.4, app_js_kb: 196.9 } }),
    own: ['app_js_kb'],
  });
  assert.equal(other.ok, true, other.lines.join('\n'));
});

test('each budget is judged alone: one with a line, one told', () => {
  const { ok, lines } = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 59.5, app_js_kb: 196.9 },
    items: [{ id: 'room-in-the-app', makes: ['app_js_kb'] }],
    mainLine: () => ({ name: 'f617e773', sizes: { app_entry_js_kb: 56.203, app_js_kb: 196.9 } }),
  });
  assert.equal(ok, false);
  const text = lines.join('\n');
  assert.match(text, /ok: room-in-the-app makes the room \(web\/bundle-room\.txt, `makes-room: app_js_kb`\)/);
  assert.match(text, /FAIL: this change leaves app_entry_js_kb with 0\.500 kB of room \(0\.8% of 60 kB\), under 2%: main \(f617e773\) had 3\.797 kB \(6\.3%\), and this change uses 3\.297 kB\./);
  assert.match(text, /open an issue \("Make room in app_entry_js_kb: …/);
  assert.match(text, /^ {4}#ISSUE makes-room: app_entry_js_kb$/m);
  assert.doesNotMatch(text, /Make room in app_js_kb/);
});

test('a budget over its limit is told as one under 2%, and what could not be measured counts as room', () => {
  const over = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 1, app_js_kb: 200.4 },
    items: [],
    mainLine: () => ({ name: 'f617e773', sizes: { app_entry_js_kb: 1, app_js_kb: 190 } }),
  });
  assert.equal(over.ok, false);
  assert.match(over.lines[0], /OVER by 0\.400 kB$/);
  assert.match(over.lines[1], /FAIL: this change leaves app_js_kb 0\.400 kB over its limit, under 2%: main \(f617e773\) had 10\.000 kB \(5\.0%\), and this change uses 10\.400 kB\./);
  const blind = verdict({
    budget: BUDGET,
    sizes: { app_entry_js_kb: 1, app_js_kb: 197 },
    items: [],
    mainLine: () => ({ name: 'f617e773', unmeasured: "its web/package-lock.json isn't this checkout's" }),
  });
  assert.equal(blind.ok, false);
  assert.match(
    blind.lines[1],
    /FAIL: this change leaves app_js_kb with 3\.000 kB of room \(1\.5% of 200 kB\), under 2%\. What main \(f617e773\) had couldn't be measured, so it counts as having had room: its web\/package-lock\.json isn't this checkout's/,
  );
});

// ---- The whole check, on a repository of its own -------------------------------------------------
//
// Its web/ builds as Salsa's does in what the check relies on: package.json's `build` (whose first
// step is the codecs', which the check leaves to this checkout), dependencies in node_modules (one
// a workspace's link), the codecs' directory, web/dist/app with an index.html and its assets, and the
// packages' dist/ files. Its app is one file of pseudo-random text, of the bytes web/app/size.txt
// names (`text`, here and in its build): about two thirds of them gzipped; @salsa/elements' dist is
// one such file too, of web/packages/elements/size.txt's bytes. The two gates' bundle.sh are
// Salsa's own.

const dirs = [];
after(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));

function text(bytes, seed) {
  let x = seed;
  let out = '';
  while (out.length < bytes) {
    x = (x * 1103515245 + 12345) % 2147483648;
    out += x.toString(36);
  }
  return out.slice(0, bytes);
}

const BUILD_MJS = `
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { seed } from 'dep';
import { tag } from '@ws/pkg';
${text}
const glue = readFileSync('packages/client/src/display/codecs/glue.js', 'utf8').trim();
const bytes = Number(readFileSync('app/size.txt', 'utf8'));
rmSync('dist', { recursive: true, force: true });
mkdirSync('dist/app/assets', { recursive: true });
writeFileSync('dist/app/index.html', '<script type="module" crossorigin src="/app/assets/app.js"></script>');
writeFileSync('dist/app/assets/app.js', '// ' + tag + ' ' + glue + '\\n' + text(bytes, seed));
writeFileSync('dist/app/assets/app.css', 'a{}');
mkdirSync('dist/app/assets/client-1');
for (const f of ['a.wasm', 'b.wasm']) writeFileSync('dist/app/assets/client-1/' + f, f);
for (const dir of ['packages/client/dist', 'packages/elements/dist']) {
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir);
}
for (const f of ['a.js', 'b.js', 'c.js', 'd.js', 'e.js', 'a.wasm', 'b.wasm']) writeFileSync('packages/client/dist/' + f, f);
writeFileSync('packages/elements/dist/salsa-elements.js', text(Number(readFileSync('packages/elements/size.txt', 'utf8')), seed + 1));
`;

/** A repository on `main` with a web/ of `bytes` (and elements of `elements`), built; `sh(…)` runs git there. */
function repo(bytes, elements = 1000) {
  const root = mkdtempSync(path.join(os.tmpdir(), 'bundle-room-test-'));
  dirs.push(root);
  const sh = (...args) => execFileSync('git', ['-C', root, '-c', 'user.name=t', '-c', 'user.email=t@example.test', ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  const put = (file, text) => {
    mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    writeFileSync(path.join(root, file), text);
  };
  sh('init', '-q', '-b', 'main');
  put('.gitignore', 'node_modules/\n/web/dist/\n/web/packages/*/dist/\n/web/packages/client/src/display/codecs/\n');
  put('web/bundle-room.txt', '# Who makes room in which budget.\n');
  put('web/package.json', JSON.stringify({ type: 'module', scripts: { codecs: 'exit 9', build: 'npm run codecs && node build.mjs' } }));
  put('web/package-lock.json', '{"lockfileVersion": 3}\n');
  put('web/build.mjs', BUILD_MJS);
  put('web/app/size.txt', String(bytes));
  put('web/packages/elements/size.txt', String(elements));
  put('web/packages/pkg/index.js', "export const tag = 'pkg-1';\n");
  put('web/packages/pkg/package.json', JSON.stringify({ name: '@ws/pkg', type: 'module', main: 'index.js' }));
  // What the app's build reads beside web/'s sources: the words of the browser tests, the tools
  // and the checks (scripts/short-classes.ts).
  put('web/tests/e2e/a.spec.ts', '// a test\n');
  put('tools/walk/walk', '// a tool\n');
  put('checks/app/gate.sh', '# a check\n');
  // What a checkout has and git doesn't: the dependencies and the codecs.
  put('web/node_modules/dep/index.js', 'export const seed = 42;\n');
  put('web/node_modules/dep/package.json', JSON.stringify({ name: 'dep', type: 'module', main: 'index.js' }));
  mkdirSync(path.join(root, 'web/node_modules/@ws'));
  symlinkSync('../../packages/pkg', path.join(root, 'web/node_modules/@ws/pkg'));
  put('web/packages/client/src/display/codecs/glue.js', 'glue-1\n');
  sh('add', '-A');
  sh('commit', '-q', '-m', 'main');
  const build = () => execFileSync('node', ['build.mjs'], { cwd: path.join(root, 'web'), stdio: 'pipe' });
  build();
  return { root, sh, put, build };
}

// 10 kB of app_js_kb: under 2% of room is over 9.8 kB.
const SMALL = [{ key: 'app_js_kb', field: 'app_js_kb', limit: 10, unit: 'kB' }];
// And 10 kB of elements_js_kb, 52.bundle's.
const ELEMENTS = [{ key: 'elements_js_kb', field: 'elements_js_kb', limit: 10, unit: 'kB' }];
/** The bytes of app whose gzip is about `size` kB (within a few bytes: gzip's own deflate isn't zlib's). */
const RATIO = gzipSync(text(14000, 42), { level: 9 }).length / 14000;
const kB = (size) => Math.round((size * 1000) / RATIO);

test('the check on a repository: the change that takes the budget under 2% is told, a line answers for it', () => {
  const { root, sh, put, build } = repo(kB(9.0));
  assert.deepEqual(check(root, { budget: SMALL }).lines.map((l) => l.replace(/[\d.]+%\)$/, 'N%)')), ['ok: every budget has 2% of its limit or more left (app_js_kb N%)']);

  sh('checkout', '-q', '-b', 'item/x');
  put('web/app/size.txt', String(kB(9.9)));
  build();
  // Uncommitted, it is the change already: web/dist/app is the working tree's.
  const dirty = check(root, { budget: SMALL });
  assert.equal(dirty.ok, false, dirty.lines.join('\n'));
  sh('commit', '-qam', 'more of the app');
  const told = check(root, { budget: SMALL });
  assert.equal(told.ok, false);
  const base = sh('rev-parse', 'main').slice(0, 8);
  const m = new RegExp(`^  FAIL: this change leaves app_js_kb with 0\\.\\d{3} kB of room \\(\\d\\.\\d% of 10 kB\\), under 2%: main \\(${base}\\) had (\\d\\.\\d{3}) kB \\(\\d+\\.\\d%\\), and this change uses (\\d\\.\\d{3}) kB\\.$`).exec(told.lines[1]);
  assert.ok(m, told.lines.join('\n'));
  assert.ok(Number(m[1]) > 0.9 && Number(m[1]) < 1.1, `main had about 1 kB of room: ${m[1]}`);
  assert.ok(Number(m[2]) > 0.8 && Number(m[2]) < 1.0, `the change uses about 0.9 kB: ${m[2]}`);
  assert.deepEqual(dirty.lines, told.lines);

  // A line that says who makes the room, committed with the work, answers for it.
  put('web/bundle-room.txt', '# Who makes room in which budget.\n#7 makes-room: app_js_kb\nroom-in-the-app makes-room: app_js_kb\n');
  assert.deepEqual(roomItems(root), [
    { id: '#7', makes: ['app_js_kb'] },
    { id: 'room-in-the-app', makes: ['app_js_kb'] },
  ]);
  const answered = check(root, { budget: SMALL });
  assert.equal(answered.ok, true, answered.lines.join('\n'));
  assert.equal(answered.lines[1], '  ok: #7, room-in-the-app make the room (web/bundle-room.txt, `makes-room: app_js_kb`)');

  // The change that makes the room takes its line out of the file main has, and can't promise its
  // own room: it is held to it, and another line that makes room in the budget doesn't answer for it.
  sh('add', '-A');
  sh('commit', '-qm', 'who makes the room');
  sh('branch', '-f', 'main', 'HEAD');
  sh('checkout', '-q', '-b', 'item/room');
  put('web/bundle-room.txt', '# Who makes room in which budget.\nroom-in-the-app makes-room: app_js_kb\n');
  const promised = check(root, { budget: SMALL });
  assert.equal(promised.ok, false);
  assert.match(promised.lines[1], /^  FAIL: this is the change that makes room in app_js_kb \(it takes a line `makes-room: app_js_kb` out of web\/bundle-room\.txt\), and it leaves 0\.\d{3} kB of room \(\d\.\d%\), under 2%/);
  sh('commit', '-qam', 'the room, said to be made');
  assert.deepEqual(check(root, { budget: SMALL }).lines, promised.lines, 'committed, it is the same change');
  // With the room made, it passes.
  put('web/app/size.txt', String(kB(9.0)));
  build();
  assert.equal(check(root, { budget: SMALL }).ok, true);
});

test("the packages' check on a repository: a change to the elements that takes elements_js_kb under 2% is told, as 52.bundle's", () => {
  const { root, sh, put, build } = repo(kB(3), kB(9.0));
  const packages = { gate: GATES.packages, budget: ELEMENTS };
  assert.deepEqual(check(root, packages).lines.map((l) => l.replace(/[\d.]+%\)$/, 'N%)')), ['ok: every budget has 2% of its limit or more left (elements_js_kb N%)']);

  sh('checkout', '-q', '-b', 'item/x');
  put('web/packages/elements/size.txt', String(kB(9.9)));
  build();
  sh('commit', '-qam', 'more of the elements');
  const told = check(root, packages);
  assert.equal(told.ok, false, told.lines.join('\n'));
  const base = sh('rev-parse', 'main').slice(0, 8);
  const m = new RegExp(`^  FAIL: this change leaves elements_js_kb with 0\\.\\d{3} kB of room \\(\\d\\.\\d% of 10 kB\\), under 2%: main \\(${base}\\) had (\\d\\.\\d{3}) kB \\(\\d+\\.\\d%\\), and this change uses (\\d\\.\\d{3}) kB\\.$`).exec(told.lines[1]);
  assert.ok(m, told.lines.join('\n'));
  assert.ok(Number(m[2]) > 0.8 && Number(m[2]) < 1.0, `the change uses about 0.9 kB: ${m[2]}`);
  const rest = told.lines.slice(2).join('\n');
  assert.match(rest, /may not fit, and would be the one that 52\.bundle fails/);
  assert.match(rest, /The limits are the project's \(52\.bundle's, in its gate\)/);
  assert.match(rest, /^ {4}#ISSUE makes-room: elements_js_kb$/m);
  // The app's line holds the app's budgets, which this change leaves as they were.
  assert.equal(check(root, { budget: SMALL }).ok, true);

  put('web/bundle-room.txt', 'room-in-the-elements makes-room: elements_js_kb\n');
  const answered = check(root, packages);
  assert.equal(answered.ok, true, answered.lines.join('\n'));
  assert.equal(answered.lines[1], '  ok: room-in-the-elements makes the room (web/bundle-room.txt, `makes-room: elements_js_kb`)');
});

test('the check on a repository: under 2% on main already, a change is not told; with its web/ untouched nothing is built', () => {
  const { root, sh, put, build } = repo(kB(9.9));
  sh('checkout', '-q', '-b', 'item/x');
  put('README.md', 'a change to the docs\n');
  sh('add', '-A');
  sh('commit', '-qm', 'docs');
  // Without the codecs no web/ can be built here, and main would be unmeasured: it is
  // this checkout's own, which is measured already.
  const codecs = path.join(root, 'web/packages/client/src/display/codecs');
  rmSync(codecs, { recursive: true });
  const same = check(root, { budget: SMALL });
  assert.equal(same.ok, true, same.lines.join('\n'));
  assert.match(same.lines[1], /^  ok: it was NEAR on main already \(\w{8}: 0\.\d{3} kB of room\), and this change uses 0\.000 kB\./);
  put('web/app/size.txt', String(kB(9.95)));
  const blind = check(root, { budget: SMALL });
  assert.equal(blind.ok, false, 'with a change to web/, main is built');
  assert.match(blind.lines[1], /couldn't be measured, so it counts as having had room: this checkout has no web\/packages\/client\/src\/display\/codecs \(just web-build makes it\)$/);
  put('web/packages/client/src/display/codecs/glue.js', 'glue-1\n');

  build();
  sh('commit', '-qam', 'more of the app');
  const more = check(root, { budget: SMALL });
  assert.equal(more.ok, true, more.lines.join('\n'));
  assert.match(more.lines[1], /^  ok: it was NEAR on main already \(\w{8}: 0\.\d{3} kB of room\), and this change uses 0\.0\d{2} kB\. No line of web\/bundle-room\.txt makes room in it/);
});

test('main is measured from its commit, with its tests, tools and checks, and the checkout\'s dependencies and codecs', () => {
  const { root, sh, put, build } = repo(kB(3));
  const scratch = mkdtempSync(path.join(os.tmpdir(), 'bundle-room-test-'));
  dirs.push(scratch);
  const main = sh('rev-parse', 'HEAD').trim();
  // The working tree moves on: the app, and the workspace package the app's build reads.
  put('web/app/size.txt', String(kB(6)));
  put('web/packages/pkg/index.js', "export const tag = 'pkg-2-which-is-longer';\n");
  build();
  const was = measureCommit(root, main, path.join(scratch, 'main'));
  const now = measureWorking(root, path.join(scratch, 'self'));
  assert.ok(was.app_js_kb > 2.9 && was.app_js_kb < 3.2, JSON.stringify(was));
  assert.ok(now.app_js_kb > 5.9 && now.app_js_kb < 6.3, JSON.stringify(now));
  const app = (dir) => execFileSync('head', ['-c', '40', path.join(scratch, dir, 'web/dist/app/assets/app.js')], { encoding: 'utf8' });
  assert.match(app('main'), /^\/\/ pkg-1 glue-1\n/, "main's own workspace package, this checkout's codecs");
  assert.match(app('self'), /^\/\/ pkg-2-which-is-longer glue-1\n/);
  for (const dir of ['main', 'self']) {
    for (const read of ['web/tests/e2e/a.spec.ts', 'tools/walk/walk', 'checks/app/gate.sh']) assert.ok(existsSync(path.join(scratch, dir, read)), `${dir}/${read}`);
  }
  assert.deepEqual(readdirSync(path.join(scratch, 'main/web/node_modules')).sort(), ['@ws', 'dep']);
  // --self: the working tree built that way has web/dist/app's sizes, and says when it hasn't.
  assert.deepEqual(self(root, { budget: [...SMALL, ...ELEMENTS] }).ok, true);
  put('web/app/size.txt', String(kB(6.1)));
  put('web/packages/elements/size.txt', '2000');
  const stale = self(root, { budget: [...SMALL, ...ELEMENTS] });
  assert.equal(stale.ok, false);
  assert.match(stale.lines[0], /^FAIL: app_js_kb: this checkout's build has [\d.]+ kB, and its web\/ built as main's is has [\d.]+$/);
  assert.match(stale.lines[1], /^FAIL: elements_js_kb: this checkout's build has [\d.]+ kB, and its web\/ built as main's is has [\d.]+$/);
});

test('a main that cannot be built here is unmeasured, with why: its lockfile, its build', () => {
  const { root, sh, put, build } = repo(kB(9.0));
  const scratch = mkdtempSync(path.join(os.tmpdir(), 'bundle-room-test-'));
  dirs.push(scratch);
  const main = sh('rev-parse', 'HEAD').trim();
  sh('checkout', '-q', '-b', 'item/x');
  put('web/package-lock.json', '{"lockfileVersion": 3, "packages": {"node_modules/new": {}}}\n');
  put('web/app/size.txt', String(kB(9.9)));
  build();
  sh('commit', '-qam', 'a dependency, and more of the app');
  assert.throws(() => measureCommit(root, main, path.join(scratch, 'lock')), (e) => e instanceof Unmeasured && /its web\/package-lock\.json isn't this checkout's/.test(e.message));
  const told = check(root, { budget: SMALL });
  assert.equal(told.ok, false);
  assert.match(told.lines[1], /What main \(\w{8}\) had couldn't be measured, so it counts as having had room: its web\/package-lock\.json isn't this checkout's, and its dependencies aren't installed here$/);

  // A main whose build fails: the step, its exit, and what it said.
  sh('checkout', '-q', 'main');
  put('web/build.mjs', "console.error('no such thing: the app');\nprocess.exit(3);\n");
  sh('commit', '-qam', 'a build that fails');
  const broken = sh('rev-parse', 'HEAD').trim();
  assert.throws(
    () => measureCommit(root, broken, path.join(scratch, 'broken')),
    (e) => e instanceof Unmeasured && /its build failed in .*broken\/web, at `node build\.mjs` \(exit 3\):\n  no such thing: the app/.test(e.message),
  );
});
