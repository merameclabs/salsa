// The harness browser's own test: a headless browser, in a state directory of its own, against a
// page served here over HTTPS with a self-signed certificate and a CSP that forbids inline scripts
// and eval, as Salsa's does. It covers a command's --help and its usage errors (the browser and its
// page kept), select, fill (--file too), reload, cookies, theme, download, axe, overflow --here (with scrollbars that
// take room), open --strict-tls, --phone and tap, a command that isn't one, a stop followed at once
// by a start, and resize (headed Chromium and Firefox too, on an Xvfb display of its own, with
// screen-xy's real click in Firefox) (checks/harness/gate.sh runs it). Run it by hand with
// `nix develop -c node tools/harness/test-browser.mjs`.
//
// Its five parts (three of headless Chromium: the commands, theme, and the pages and windows; headed
// Chromium; headed Firefox) run side by side, each with a browser, a state directory, fixture servers
// and (headed) an X display of its own, as a person's browser runs beside another's: a part's lines
// are prefixed with its name, and a failure names it. One at a time, the headless commands alone took
// 10 s, most of it the CLI's own start (about 70 ms) for each of their 113 commands.

import assert from 'node:assert/strict';
import { execFile, execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const BROWSER = path.join(HERE, 'browser');
const tmp = fs.mkdtempSync(path.join(process.env.GATE_TMP || os.tmpdir(), 'harness-browser-'));

const PAGE = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>harness fixture</title></head>
<body><main>
<h1>Harness fixture</h1>
<label for="pick">Fruit</label>
<select id="pick"><option value="a">Apple</option><option value="b">Banana</option></select>
<p>Picked: <output id="picked">none</output></p>
<label for="name">Name</label> <input id="name" value="old text"> <output id="typed">none</output>
<p><a id="file" href="/report">The report</a> <button id="blob">Export</button></p>
<p>Loads: <output id="loads">LOADS</output></p>
<div id="bad"><img src="/pixel.png"></div>
</main><script src="/app.js"></script></body></html>`;

const APP = `
try { eval('1'); document.body.dataset.eval = 'allowed'; } catch { document.body.dataset.eval = 'blocked'; }
document.getElementById('pick').addEventListener('change', (e) => {
  document.getElementById('picked').textContent = e.target.value;
});
document.getElementById('name').addEventListener('input', (e) => {
  document.getElementById('typed').textContent = e.target.value || 'empty';
});
document.getElementById('blob').addEventListener('click', () => {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob(['x,y\\n1,2\\n'], { type: 'text/csv' }));
  a.download = 'export.csv';
  a.click();
});`;

// The app's theme, as `browser theme` reads it (THEME_KEY in web/app/src/theme.ts).
const THEME_KEY = /export const THEME_KEY\s*=\s*'([^']+)'/.exec(fs.readFileSync(path.join(HERE, '../../web/app/src/theme.ts'), 'utf8'))[1];
// A page that shows the theme kept under it, as the app does, but late (a moment after its load)
// and through a colour transition of 600 ms: what `browser theme` waits out before it answers.
const THEMED = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>themed fixture</title><link rel="stylesheet" href="/themed.css"></head>
<body><main><h1>Themed fixture</h1></main><script src="/themed.js"></script></body></html>`;
const THEMED_CSS = `body { background: rgb(255, 255, 255); color: rgb(0, 0, 0); transition: background-color 600ms linear, color 600ms linear }
html[data-theme="dark"] body { background: rgb(0, 0, 0); color: rgb(255, 255, 255) }`;
const THEMED_JS = `
const kept = localStorage.getItem(${JSON.stringify(THEME_KEY)});
const theme = kept === 'light' || kept === 'dark' ? kept : matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
addEventListener('load', () => setTimeout(() => (document.documentElement.dataset.theme = theme), 100));`;

const PIXEL = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);

/** A request handler with a count of its own of how many times it served the page: what a reload shows. */
const handler = () => {
  let loads = 0;
  return (req, res) => serve(req, res, () => ++loads);
};
function serve(req, res, load) {
  const csp = "default-src 'self'; img-src 'self' data:";
  if (req.url === '/') {
    res.writeHead(200, { 'content-type': 'text/html', 'content-security-policy': csp, 'cache-control': 'no-store' });
    res.end(PAGE.replace('LOADS', String(load())));
  }
  else if (req.url === '/themed') res.writeHead(200, { 'content-type': 'text/html', 'content-security-policy': csp }).end(THEMED);
  else if (req.url === '/themed.css') res.writeHead(200, { 'content-type': 'text/css' }).end(THEMED_CSS);
  else if (req.url === '/themed.js') res.writeHead(200, { 'content-type': 'text/javascript' }).end(THEMED_JS);
  else if (req.url === '/app.js') res.writeHead(200, { 'content-type': 'text/javascript' }).end(APP);
  else if (req.url === '/pixel.png') res.writeHead(200, { 'content-type': 'image/png' }).end(PIXEL);
  else if (req.url === '/report') {
    res.writeHead(200, { 'content-type': 'text/plain', 'content-disposition': 'attachment; filename="report.txt"' }).end('the report\n');
  } else res.writeHead(404).end();
}

const listen = (server) => new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve(server.address().port)));

const key = path.join(tmp, 'key.pem');
const cert = path.join(tmp, 'cert.pem');
execFileSync('openssl', [
  'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-days', '1',
  '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1', '-keyout', key, '-out', cert,
], { stdio: 'ignore' });
const tls = { key: fs.readFileSync(key), cert: fs.readFileSync(cert) };

/** A part of the test: its name, a directory of its own (the browser's state, evidence, downloads),
 * the fixture over HTTPS and HTTP on servers of its own, and the browser CLI run in that state. */
async function part(name) {
  const dir = path.join(tmp, name);
  const env = { ...process.env, HARNESS_STATE_DIR: path.join(dir, 'state'), HARNESS_EVIDENCE: path.join(dir, 'evidence') };
  fs.mkdirSync(dir);
  const secure = https.createServer(tls, handler());
  const plain = http.createServer(handler());
  const httpsUrl = `https://127.0.0.1:${await listen(secure)}/`;
  const httpUrl = `http://127.0.0.1:${await listen(plain)}/`;
  /** Runs the browser CLI (asynchronously: this process serves the page); returns { code, out, err }. */
  async function browser(args, opts = {}) {
    const r = await new Promise((resolve) => {
      const child = execFile(BROWSER, args, { env, encoding: 'utf8', cwd: opts.cwd ?? dir, timeout: opts.timeout ?? 90_000 }, (error, stdout, stderr) =>
        resolve({ code: error ? (error.code ?? 1) : 0, stdout, stderr }),
      );
      child.stdin.end(opts.input ?? '');
    });
    const step = `browser ${args.join(' ')} → ${r.code}\n${r.stdout}${r.stderr}`;
    console.log(step.trimEnd().replace(/^/gm, `[${name}] `));
    return { code: r.code, out: r.stdout, err: r.stderr, step };
  }
  async function ok(args, opts) {
    const r = await browser(args, opts);
    assert.equal(r.code, 0, r.step);
    return r.out;
  }
  const close = () => {
    secure.close();
    plain.close();
  };
  return { name, dir, env, httpsUrl, httpUrl, browser, ok, close };
}

/** An X display of the test's own (the dev shell's Xvfb): { pid, display, child }. */
function display() {
  return new Promise((resolve, reject) => {
    // As the desk's own (tools/harness/desk's xvfb_args says why): at 96 dpi, at which Firefox's CSS
    // pixel is the screen's, and -noreset, or a browser that connects as Xvfb resets finds no display.
    const child = spawn('Xvfb', ['-displayfd', '3', '-screen', '0', '1280x800x24', '-dpi', '96', '-nolisten', 'tcp', '-noreset'], {
      stdio: ['ignore', 'ignore', 'pipe', 'pipe'],
    });
    let err = '';
    child.stderr.on('data', (d) => (err += d));
    child.on('error', (e) => reject(new Error(`Xvfb didn't start (${e.message}): run this inside \`nix develop\`, whose shell has it`)));
    child.on('exit', (code) => reject(new Error(`Xvfb exited (${code}): ${err.slice(-600)}`)));
    let out = '';
    child.stdio[3].on('data', (d) => {
      out += d;
      if (out.includes('\n')) resolve({ pid: child.pid, display: Number(out.trim()), child });
    });
  });
}

/** Headless Chromium: the commands, their usage errors and --help, select, fill, reload and cookies. */
async function headless({ env, dir, httpsUrl, httpUrl, browser, ok }, xvfb) {
  // A command that isn't one fails with the commands there are, in a line, with no browser running…
  const early = await browser(['relaod']);
  assert.equal(early.code, 1, early.step);
  assert.match(early.err, /^browser: no command relaod\. The commands: start, stop, status, open, reload, pages, .*webauthn \(browser --help/);
  assert.equal(early.err.trim().split('\n').length, 1);
  assert.match((await browser(['reload'])).err, /no browser is running/);

  await ok(['start', '--headless']);
  // theme: a page with no storage of its own (the first, blank one) can't keep one, and says so.
  const blank = await browser(['theme', 'dark']);
  assert.equal(blank.code, 1, blank.step);
  assert.match(blank.err, /page 0 \(about:blank\) can't keep a theme: .*Open the app first/);
  // …and with one.
  const late = await browser(['relaod']);
  assert.equal(late.code, 1, late.step);
  assert.equal(late.err, early.err);
  assert.equal((await browser(['constructor'])).code, 1, 'not a command, though every object has one');

  // The first context accepts the self-signed certificate.
  assert.match(await ok(['open', httpsUrl]), /page 0: .*harness fixture/);
  // The page's CSP forbids eval to its own scripts, as Salsa's does: what axe is injected past.
  assert.equal((await ok(['eval', 'document.body.dataset.eval'])).trim(), 'blocked');
  // wait across a navigation: the first poll's page goes while it is read (its context is
  // destroyed), and the next poll reads the new page (a form submitted under a wait).
  const away = "location.search === '?gone' || new Promise((r) => { location.search = '?gone'; setTimeout(() => r(false), 5000); })";
  assert.match(await ok(['wait', away, '--timeout', '20']), /ok/);
  await ok(['open', httpsUrl]);

  // select: by label and by value, and the page sees the change.
  assert.match(await ok(['select', '#pick', 'Banana']), /selected b in #pick/);
  assert.equal((await ok(['eval', "document.getElementById('picked').textContent"])).trim(), 'b');
  assert.match(await ok(['select', 'internal:label="Fruit"', 'a']), /selected a/);
  const cherry = await browser(['select', '#pick', 'Cherry']);
  assert.notEqual(cherry.code, 0, 'an option that is not there fails');
  assert.match(cherry.err, /no option Cherry; its options \(value: label\): a: Apple · b: Banana/);
  assert.match((await browser(['select', 'h1', 'a'])).err, /is not a <select>/);

  // fill: replaces the field's text, and the page sees an input event; '' empties it.
  assert.match(await ok(['fill', 'internal:label="Name"', 'new “text”']), /filled internal:label="Name" \(10 characters\)/);
  assert.equal((await ok(['eval', "document.getElementById('typed').textContent"])).trim(), 'new “text”');
  await ok(['fill', '#name', '']);
  assert.equal((await ok(['eval', "document.getElementById('typed').textContent"])).trim(), 'empty');
  assert.notEqual((await browser(['fill', '#name'])).code, 0, 'fill needs TEXT');
  assert.match((await browser(['fill', 'h1', 'x'])).err, /Element is not an <input>/);
  // fill --file: a file's text as it is, relative to the caller's directory (a PEM longer than an
  // argument may be: 181 KB failed as one), or with `-` stdin's (text that starts with --).
  const pem = `-----BEGIN CERTIFICATE-----\n${'QUJD'.repeat(50_000)}\n-----END CERTIFICATE-----\n`;
  fs.writeFileSync(path.join(dir, 'ca.pem'), pem);
  await ok(['eval', "(() => { const t = document.createElement('textarea'); t.id = 'pem'; t.setAttribute('aria-label', 'PEM'); document.querySelector('main').append(t); return 1; })()"]);
  assert.match(await ok(['fill', '#pem', '--file', 'ca.pem']), new RegExp(`^filled #pem \\(${pem.length} characters\\)`));
  // Read back in the page: 200 kB would be too long an argument for eval too.
  const filled = "(v => [v.length, v.split('\\n').map((l) => l.replaceAll('QUJD', '')).join('|')].join(' '))(document.getElementById('pem').value)";
  assert.equal((await ok(['eval', filled])).trim(), `${pem.length} -----BEGIN CERTIFICATE-----||-----END CERTIFICATE-----|`);
  assert.match(await ok(['fill', '#name', '--file', '-'], { input: '--looks like a flag' }), /\(19 characters\)/);
  assert.equal((await ok(['eval', "document.getElementById('typed').textContent"])).trim(), '--looks like a flag');
  const both = await browser(['fill', '#name', 'x', '--file', 'ca.pem']);
  assert.equal(both.code, 2, both.step);
  assert.match(both.err, /usage: browser fill SELECTOR --file PATH \(the text is the file's: no TEXT beside it\)/);
  const unread = await browser(['fill', '#name', '--file', 'nope.pem']);
  assert.equal(unread.code, 1, unread.step);
  assert.match(unread.err, /fill: can't read nope\.pem: ENOENT/);
  assert.equal((await ok(['eval', "document.getElementById('name').value"])).trim(), '--looks like a flag', 'a refused fill leaves the field');

  // reload: the page as the server has it now, loaded (its script ran); what was typed is gone.
  await ok(['fill', '#name', 'typed before the reload']);
  const before = Number((await ok(['eval', "document.getElementById('loads').textContent"])).trim());
  assert.match(await ok(['reload']), /^page 0: reloaded https:\/\/127\.0\.0\.1:\d+\/ · harness fixture/);
  assert.equal(Number((await ok(['eval', "document.getElementById('loads').textContent"])).trim()), before + 1);
  assert.equal((await ok(['eval', "document.getElementById('name').value"])).trim(), 'old text');
  assert.equal((await ok(['eval', 'document.body.dataset.eval'])).trim(), 'blocked');
  const now = await browser(['reload', 'now']);
  assert.equal(now.code, 2, now.step);
  assert.match(now.err, /usage: browser reload/);

  // cookies: the current page's context's, and clear removes them (by name, then all), as a
  // session that ended without a sign-out.
  assert.match(await ok(['cookies']), /^page 0: no cookies/);
  await ok(['eval', "document.cookie = 'one=1; path=/'; document.cookie = 'two=2; path=/'"]);
  const jar = (await ok(['cookies'])).trim().split('\n').sort();
  assert.deepEqual(jar, ['one\t127.0.0.1/', 'two\t127.0.0.1/']);
  const absent = await browser(['cookies', 'clear', 'three']);
  assert.equal(absent.code, 1, absent.step);
  assert.match(absent.err, /no cookie three \(its cookies: (one, two|two, one)\)/);
  assert.match(await ok(['cookies', 'clear', 'one']), /^page 0: removed one/);
  assert.equal((await ok(['eval', 'document.cookie'])).trim(), 'two=2');
  assert.match(await ok(['cookies', 'clear']), /^page 0: removed two/);
  assert.match(await ok(['cookies']), /^page 0: no cookies/);
  const wrong = await browser(['cookies', 'eat']);
  assert.equal(wrong.code, 2, wrong.step);
  assert.match(wrong.err, /usage: browser cookies/);

  // A command's --help (or -h), anywhere before a `--`, prints its lines of the usage, and a
  // command typed wrong fails with exit 2: neither reaches the browser, whose page stays as it was.
  await ok(['fill', '#name', 'kept across usage errors']);
  for (const [args, lines] of [
    [['screenshot', '--help'], /^ {2}browser screenshot \[PATH\] \[--full\] \[--selector SEL\]\n\n`browser --help` lists every command/],
    [['overflow', '--width', '900', '--help'], /^ {2}browser overflow \[--width W\]\.\.\. .*\n {30,}what scrolls sideways[^]*Exits 1 for an overflow/],
    [['page', '-h'], /^ {2}browser pages \| page N \| close \[N\]\n\n/],
  ]) {
    const r = await browser(args);
    assert.equal(r.code, 0, r.step);
    assert.match(r.out, lines, r.step);
    assert.doesNotMatch(r.out, /browser click/, r.step);
  }
  assert.match((await browser(['relaod', '--help'])).err, /^browser: no command relaod\./);
  for (const [args, said] of [
    [['select', '--x'], /^browser: select takes no --x \(it takes no flags; put `--` before an argument that starts with --\)\. `browser select --help` says what it takes$/m],
    [['fill', '--x'], /^browser: fill takes no --x \(its flags: --file; put `--` before an argument that starts with --\)\. `browser fill --help` says what it takes$/m],
    [['screenshot', '--selector'], /^browser: screenshot: --selector needs a value\. `browser screenshot --help`/m],
    [['screenshot', '--help-me'], /^browser: screenshot takes no --help-me \(its flags: --full, --selector;/m],
    [['theme', 'dark', '--timout', '5'], /^browser: theme takes no --timout \(its flags: --timeout;/m],
  ]) {
    const r = await browser(args);
    assert.equal(r.code, 2, r.step);
    assert.match(r.err, said, r.step);
  }
  // The daemon refuses one too, for a client that didn't check (exit 2's code in its answer), and
  // stays: what it is sent is checked where it runs, as well as where it was typed.
  const { port } = JSON.parse(fs.readFileSync(path.join(env.HARNESS_STATE_DIR, 'browser.json'), 'utf8'));
  const raw = await new Promise((resolve, reject) => {
    const req = http.request({ host: '127.0.0.1', port, method: 'POST', path: '/' }, (res) => {
      let data = '';
      res.setEncoding('utf8');
      res.on('data', (c) => (data += c));
      res.on('end', () => resolve(JSON.parse(data)));
    });
    req.on('error', reject);
    req.end(JSON.stringify({ cmd: 'screenshot', argv: ['--selector'], cwd: dir }));
  });
  assert.deepEqual(raw, { ok: false, error: 'screenshot: --selector needs a value. `browser screenshot --help` says what it takes', code: 2 });
  // After `--`, an argument that starts with -- is the command's, as typed.
  await ok(['eval', "document.getElementById('name').focus(), 1"]);
  await ok(['type', '--delay', '0', '--', ' --x']);
  assert.match(await ok(['pages']), /^\* 0 {2}https:\/\/127\.0\.0\.1:\d+\/ {2}harness fixture$/m);
  assert.equal((await ok(['eval', "document.getElementById('name').value"])).trim(), 'kept across usage errors --x');
}

/** Headless Chromium: theme, kept across a reload, and on a page that shows none. */
async function headlessTheme({ httpsUrl, browser, ok }) {
  await ok(['start', '--headless']);
  // theme: kept, the page reloaded, and the answer only once the page shows it with no transition
  // still running (the page sets it 100 ms after its load, through 600 ms of transition).
  await ok(['open', `${httpsUrl}themed`]);
  const shown = async () => JSON.parse(await ok(['eval', `JSON.stringify([document.documentElement.dataset.theme, getComputedStyle(document.body).backgroundColor, document.getAnimations().length, localStorage.getItem(${JSON.stringify(THEME_KEY)})])`]));
  assert.match(await ok(['theme', 'dark']), /^page 0: theme dark \(kept: dark\) · https:\/\/127\.0\.0\.1:\d+\/themed$/m);
  assert.deepEqual(await shown(), ['dark', 'rgb(0, 0, 0)', 0, 'dark']);
  // Kept: a reload shows it again.
  await ok(['reload']);
  await ok(['wait', "document.documentElement.dataset.theme === 'dark'"]);
  assert.match(await ok(['theme', 'light']), /^page 0: theme light \(kept: light\)/);
  assert.deepEqual(await shown(), ['light', 'rgb(255, 255, 255)', 0, 'light']);
  // system: the key removed, and the browser's own scheme (Playwright's: light) shown.
  await ok(['theme', 'dark']);
  assert.match(await ok(['theme', 'system']), /^page 0: theme light \(kept: system, the browser's light\)/);
  assert.deepEqual(await shown(), ['light', 'rgb(255, 255, 255)', 0, null]);
  for (const bad of [['dim'], [], ['dark', 'now'], ['dark', '--timeout', '0']]) {
    const r = await browser(['theme', ...bad]);
    assert.match(r.err, /usage: browser theme light\|dark\|system \[--timeout S\] \(got /, r.step);
  }
  // A page that shows no theme (not the app) fails, and says what it shows.
  await ok(['open', httpsUrl]);
  const plain = await browser(['theme', 'dark', '--timeout', '1']);
  assert.equal(plain.code, 1, plain.step);
  assert.match(plain.err, /kept dark but shows no theme \(no data-theme on <html>: is it the app\?\), not dark, 1 s after its load/);
}

/** Headless Chromium: download, axe, --strict-tls, overflow --here, then a start right after a stop,
 * a window of its own at --scale 2, and a phone. */
async function headlessPages({ env, dir, httpsUrl, httpUrl, browser, ok }) {
  await ok(['start', '--headless']);
  await ok(['open', httpsUrl]);
  // download: a server attachment into a directory, under the name the page suggested.
  const into = path.join(dir, 'into');
  fs.mkdirSync(into);
  const got = await ok(['download', '#file', into]);
  assert.match(got, /suggested name: report\.txt/);
  assert.equal(fs.readFileSync(path.join(into, 'report.txt'), 'utf8'), 'the report\n');
  // A blob URL's download, to a path relative to the caller's directory.
  const rel = await ok(['download', 'text=Export', 'out/saved.csv'], { cwd: into });
  assert.match(rel, /suggested name: export\.csv/);
  assert.equal(fs.readFileSync(path.join(into, 'out', 'saved.csv'), 'utf8'), 'x,y\n1,2\n');
  // No PATH: the evidence directory.
  await ok(['download', '#file']);
  assert.ok(fs.existsSync(path.join(env.HARNESS_EVIDENCE, 'report.txt')));
  // A click that starts no download fails, and says so.
  const none = await browser(['download', 'h1', into, '--timeout', '0.2']);
  assert.notEqual(none.code, 0);
  assert.match(none.err, /started no download/);

  // axe: the image without alt text, under the CSP; exit 1 with violations.
  const axe = await browser(['axe']);
  assert.equal(axe.code, 1, axe.step);
  assert.match(axe.out, /image-alt \(critical\)/);
  assert.match(axe.out, /#bad > img|"img"/);
  assert.match(axe.out, /wcag22aa/);
  const json = await browser(['axe', '--json']);
  assert.equal(json.code, 1);
  assert.ok(JSON.parse(json.out).some((v) => v.id === 'image-alt'));
  // Within a part of the page that has none: exit 0. A second run reuses the injected axe.
  assert.match(await ok(['axe', '--selector', 'text=Picked:']), /no violations/);

  // --strict-tls: a context that refuses the self-signed certificate, and says it did.
  const strict = await browser(['open', httpsUrl, '--new', '--strict-tls']);
  assert.notEqual(strict.code, 0);
  assert.match(strict.err, /refused .* certificate \(net::ERR_CERT_[A-Z_]+\)/);
  assert.match(await ok(['pages']), /\* 1 .*\(strict TLS\)/);
  // The same context opens a page with no certificate error.
  assert.match(await ok(['open', httpUrl]), /page 1: .*harness fixture/);
  // The first context still accepts it.
  await ok(['page', '0']);
  assert.match(await ok(['open', httpsUrl]), /page 0: /);
  assert.notEqual((await browser(['open', httpsUrl, '--strict-tls'])).code, 0, '--strict-tls needs --new');

  // overflow --here: the page as it is, at its width. A box that clips a table 2000 px wide names
  // both by their test ids; the same box not clipping lets the table take the page past the window.
  await ok(['page', '0']);
  assert.match(await ok(['overflow', '--here']), /at 1280 px: no overflow/);
  await ok(['eval', `(() => {
    const box = document.createElement('div');
    box.dataset.testid = 'fixture-box';
    box.style.cssText = 'width: 200px; overflow: hidden';
    const wide = document.createElement('table');
    wide.dataset.testid = 'fixture-wide';
    wide.style.width = '2000px';
    wide.insertRow().insertCell().textContent = 'wide';
    box.append(wide);
    document.querySelector('main').append(box);
  })()`]);
  const clipped = await browser(['overflow', '--here']);
  assert.equal(clipped.code, 1, clipped.step);
  assert.match(clipped.out, /1 overflow\(s\)\n  ✗ clips fixture-box by 1800 px \(widest inside: fixture-wide, 2000 px wide\)/);
  await ok(['eval', "document.querySelector('[data-testid=fixture-box]').style.overflow = 'visible'"]);
  const past = await browser(['overflow', '--here', '--json']);
  assert.equal(past.code, 1, past.step);
  const kinds = JSON.parse(past.out).found.map((f) => `${f.kind} ${f.what}`);
  assert.ok(kinds.includes('page the page') && kinds.includes('past fixture-wide'), past.step);
  // Its scrollbars take room (Playwright's headless default hides them): a list that scrolls when
  // it must, in a column of a fixed height, takes its scrollbar's height from the screen under it.
  await ok(['eval', `(() => {
    document.querySelector('[data-testid=fixture-box]').remove();
    const column = document.createElement('div');
    column.style.cssText = 'display: flex; flex-direction: column; height: 200px; width: 300px';
    const list = document.createElement('div');
    list.dataset.testid = 'fixture-list';
    list.style.cssText = 'overflow-x: auto; flex: none';
    list.innerHTML = '<span style="display: inline-block; width: 100px">tabs</span>';
    const screen = document.createElement('div');
    screen.dataset.testid = 'fixture-screen';
    screen.style.cssText = 'flex: 1';
    column.append(list, screen);
    document.querySelector('main').append(column);
  })()`]);
  const bar = await browser(['overflow', '--here']);
  assert.equal(bar.code, 1, bar.step);
  assert.match(bar.out, /1 overflow\(s\)\n  ✗ scrollbar fixture-list by 15 px \(it resizes fixture-screen\)/);
  assert.equal((await ok(['eval', "document.querySelector('[data-testid=fixture-list]').style.overflowX"])).trim(), 'auto', 'the measure puts the list back as it was');
  await ok(['eval', "document.querySelector('[data-testid=fixture-list]').style.scrollbarWidth = 'none'"]);
  assert.match(await ok(['overflow', '--here']), /at 1280 px: no overflow/);
  // The routes' views are routes.ts's: a view that is none is refused, with the ones there are.
  assert.match((await browser(['overflow', '--view', 'nope'])).err, /no view nope: routes\.ts's are home, sign-in, session, /);

  // stop, then start at once: the start waits for nothing and finds nothing running (the stop
  // waited for its browser to end), so it starts one of its own.
  assert.match(await ok(['stop']), /Stopped the browser/);
  assert.match(await ok(['start', '--headless', '--scale', '2', '--size', '800x600']), /^Browser started \(headless, 800x600\)/);
  await ok(['open', httpUrl]);
  // A window of its own (no viewport emulation at --scale 2): resized, the page is the size asked.
  assert.match(await ok(['resize', '375', '740']), /^window 375x740 \(the page 375x740\)/);
  assert.equal((await ok(['eval', 'innerWidth'])).trim(), '375');

  // A phone: tap is refused in a browser that isn't one; --phone is a
  // 360x740 touch screen at a ratio of 2, with a mobile user agent, where tap acts as a finger.
  assert.match((await browser(['tap', '#name'])).err, /tap needs a phone/);
  assert.match(await ok(['stop']), /Stopped the browser/);
  assert.match(await ok(['start', '--headless', '--phone']), /^Browser started \(headless, 360x740, a phone\)/);
  await ok(['open', httpUrl]);
  const phone = JSON.parse(await ok(['eval', "[innerWidth, innerHeight, devicePixelRatio, matchMedia('(any-pointer: fine)').matches, navigator.maxTouchPoints > 0, /Mobile/.test(navigator.userAgent)]"]));
  assert.deepEqual(phone, [360, 740, 2, false, true, true]);
  assert.match(await ok(['tap', '#name']), /^tapped #name/);
  assert.equal((await ok(['eval', 'document.activeElement.id'])).trim(), 'name');
}

/** Headed Chromium, on a display of the part's own: resize and its refusals. */
async function headedChromium({ env, dir, httpsUrl, httpUrl, browser, ok }, xvfb) {
  // Headed, on a display of the test's own: under Chromium's 500 px minimum it refuses, says how
  // to get the width, and leaves the window as it was.
  assert.match(await ok(['start', '--size', '800x600']), new RegExp(`headed on DISPLAY=:${xvfb.display}`));
  await ok(['open', httpUrl]);
  assert.match(await ok(['resize', '700', '600']), /^window 700x600 \(the page 700x\d+\)/);
  const narrow = await browser(['resize', '375', '740']);
  assert.equal(narrow.code, 1, narrow.step);
  assert.match(narrow.err, /can't be 375x740: it became 500x740, .*at least 500 px wide\), so it is back at 700x600\. For a page of 375x\d+: `browser stop`, then `browser start --headless --size 375x\d+`/);
  assert.equal((await ok(['eval', 'innerWidth'])).trim(), '700');
  // A window smaller than its frame leaves no page, and says so rather than suggest a size of none.
  // It is refused before it is tried: the window stays, and the 500 px minimum isn't the reason.
  const noPage = await browser(['resize', '600', '20']);
  assert.match(noPage.err, /the window can't be 600x20: a window of 600x20 leaves no page, as its frame alone is \d+x\d+\. It is still 700x600\.$/m, noPage.step);
  assert.doesNotMatch(noPage.err, /500 px|--headless/, noPage.step);
  assert.equal((await ok(['eval', 'innerWidth'])).trim(), '700');
  for (const bad of [['0', '650'], ['375.5', '740'], ['375']]) {
    const r = await browser(['resize', ...bad]);
    assert.match(r.err, new RegExp(`usage: browser resize W H, whole CSS pixels from 1 to 9000 \\(got ${bad.join(' ').replace('.', '\\.')}\\)`), bad.join(' '));
  }
  assert.match((await browser(['resize'])).err, /\(got nothing\)/);
}

/** Headed Firefox, on a display of the part's own: theme, resize, and screen-xy's real click. */
async function headedFirefox({ env, dir, httpsUrl, httpUrl, browser, ok }, xvfb) {
  // Headed Firefox: the page takes the size, under the window's minimum width too, and the command
  // returns (Juggler's own wait for it never ends on a desk). A click of the X display's own at
  // screen-xy's answer lands on that point of the page, a page narrower than its window too.
  assert.match((await browser(['start', '--firefox', '--size', '0x600'])).err, /didn't start: --size takes WxH, whole CSS pixels from 1 to 9000, not 0x600/);
  assert.match(await ok(['start', '--firefox', '--size', '800x600']), new RegExp(`Firefox, headed on DISPLAY=:${xvfb.display}`));
  await ok(['open', httpUrl]);
  // The page's desktop mode, which an RDP desktop needs (firefox-media.mjs): WebGL2 by llvmpipe, and
  // WebCodecs' H.264 by the dev shell's libavcodec.
  const mode = "VideoDecoder.isConfigSupported({ codec: 'avc1.42c028', codedWidth: 1920, codedHeight: 1080 })" +
    ".then((a) => `h264 ${a.supported} webgl2 ${document.createElement('canvas').getContext('webgl2') !== null}`)";
  assert.equal((await ok(['eval', mode])).trim(), 'h264 true webgl2 true');
  // theme: Firefox's storage and transitions as Chromium's.
  await ok(['open', `${httpUrl}themed`]);
  assert.match(await ok(['theme', 'dark']), /^page 0: theme dark \(kept: dark\)/);
  assert.equal((await ok(['eval', '[getComputedStyle(document.body).backgroundColor, document.getAnimations().length].join(" ")'])).trim(), 'rgb(0, 0, 0) 0');
  await ok(['open', httpUrl]);
  for (const [w, h] of [[900, 700], [375, 740], [800, 600]]) {
    assert.match(await ok(['resize', String(w), String(h)], { timeout: 10_000 }), new RegExp(`^viewport ${w}x${h} \\(the page ${w}x${h}\\)`));
    assert.equal((await ok(['eval', '[innerWidth, innerHeight].join("x")'])).trim(), `${w}x${h}`);
    await ok(['eval', "(window.at = undefined), addEventListener('mousedown', (e) => (window.at = `${e.clientX} ${e.clientY}`)), 1"]);
    const [sx, sy] = (await ok(['screen-xy', '50', '60'])).trim().split(' ');
    execFileSync('xdotool', ['mousemove', '--sync', sx, sy, 'click', '1'], { env: { ...process.env, DISPLAY: `:${xvfb.display}` } });
    await ok(['wait', 'window.at', '--timeout', '5']);
    assert.equal((await ok(['eval', 'window.at'])).trim(), '50 60', `a click at screen-xy 50 60 (${sx} ${sy}), at ${w}x${h}`);
  }
}

// The displays start one after the other: each takes the first free number, so two at once could
// both find the same one free.
let displays = Promise.resolve();

/** Runs a part: its browser stopped and its display ended whatever happens; returns its error, or null. */
async function run(name, test, headed) {
  let p = null;
  let xvfb = null;
  try {
    p = await part(name);
    if (headed) {
      xvfb = await (displays = displays.then(display, display));
      fs.mkdirSync(p.env.HARNESS_STATE_DIR, { recursive: true });
      fs.writeFileSync(path.join(p.env.HARNESS_STATE_DIR, 'desk.json'), JSON.stringify({ pid: xvfb.pid, display: xvfb.display }));
    }
    await test(p, xvfb);
    return null;
  } catch (e) {
    const log = p && path.join(p.env.HARNESS_STATE_DIR, 'browser.log');
    const tail = log && fs.existsSync(log) ? `\n--- ${name}'s browser.log\n${fs.readFileSync(log, 'utf8').slice(-3000)}` : '';
    return `[${name}] ${e?.message ?? e}${tail}`;
  } finally {
    if (p) {
      await p.browser(['stop']);
      p.close();
    }
    xvfb?.child.kill('SIGTERM');
  }
}

let failed = false;
try {
  const errors = (
    await Promise.all([
      run('headless', headless, false),
      run('theme', headlessTheme, false),
      run('pages', headlessPages, false),
      run('chromium', headedChromium, true),
      run('firefox', headedFirefox, true),
    ])
  ).filter((e) => e !== null);
  for (const e of errors) console.error(e);
  failed = errors.length > 0;
  if (!failed) {
    console.log('harness browser: --help after a command, usage errors (exit 2, the page kept), select, fill, reload, cookies, theme, download, axe, overflow, --strict-tls, an unknown command, stop then start, resize (headed Firefox too) and screen-xy work');
  }
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
