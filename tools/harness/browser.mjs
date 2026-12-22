// browser: a Chromium driven one shell command at a time. A small daemon holds
// the browser (Playwright, from web/node_modules) and the commands talk to it over loopback HTTP.
// When a `desk` display is running, the browser is headed on it, so `desk screenshot` shows it
// and `desk click` and `desk type` reach it as real input. See README.md in this directory.

import { spawn, spawnSync } from 'node:child_process';
import { createInterface } from 'node:readline';
import fs from 'node:fs';
import http from 'node:http';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { firefoxDesktopMode } from './firefox-media.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '../..');
// HARNESS_STATE_DIR moves the state (the harness's own test runs a browser beside a person's).
const STATE_DIR = process.env.HARNESS_STATE_DIR ? path.resolve(process.env.HARNESS_STATE_DIR) : path.join(ROOT, '.harness');
const STATE = path.join(STATE_DIR, 'browser.json');

const USAGE = `browser: drive a Chromium from the shell.

  browser start [--headless] [--size WxH] [--scale N] [--grant clipboard-read]
                [--resolve HOST=ADDR[,HOST=ADDR...]] [--node I] [--firefox [--push]] [--phone]
                [--ca FILE]
                                    --firefox: Playwright's Firefox, not Chromium (no --scale,
                                    --resolve, --grant or webauthn)
                                    --push: with --firefox, a Web Push service stand-in
                                    (tools/harness/push-service) the browser subscribes through,
                                    and its notifications allowed; status prints its URL, for
                                    the server's [notify] push_services
                                    --resolve: the browser resolves HOST to ADDR (host-resolver-rules)
                                    --ca: Chromium trusts FILE's certificates (PEM) as roots, as a
                                    person's does an authority they added: an ACME server's (Pebble's,
                                    Let's Encrypt staging's) or a private CA's, which a --strict-tls
                                    page then checks the server's chain against (NSS's database, in
                                    a home of the browser's own)
                                    --node: just dev-cluster --login's node I, at the public URL:
                                    the front's HOST:PORT goes to node I's own port (a --resolve
                                    rule; a dev cluster's node I is its own URL)
                                    --scale: the device scale factor, 1-3 (default 1), a real one
                                    (--force-device-scale-factor): devicePixelRatio is N
                                    --phone: Chromium as a phone's: a
                                    mobile browser's emulated screen, 360x740 unless --size,
                                    at --scale's ratio (default 2), with touch (pointer: coarse,
                                    <meta name="viewport"> honoured, overlay scrollbars); tap
                                    acts on it as a finger does
  browser stop | status
  browser open URL [--new [--private] [--strict-tls]]
                                    navigate (--new: in a new window; --private: in a new browser
                                    context, with cookies and storage of its own, as a private
                                    window: a second person beside the first; --strict-tls: in a
                                    new context that refuses certificate errors, as a person's
                                    browser does, where the others accept them)
  browser reload                    load the current page again, as it is now, and wait for its load
  browser pages | page N | close [N]
  browser cookies [clear [NAME...]] the current page's context's cookies (name, domain, path,
                                    httpOnly), or clear removes them (all, or each NAME), as a
                                    session that ended without a sign-out (an expired one, a
                                    cookie cleared): the page stays as it is until it asks again
  browser theme light|dark|system [--timeout S]
                                    the app's theme: kept in the page's storage (the user's menu's
                                    salsa.theme), the page reloaded, and the theme it shows waited
                                    for, with no colour transition left running (as the e2e
                                    suite's withTheme); prints the theme now in force
  browser screenshot [PATH] [--full] [--selector SEL]
  browser click SELECTOR | --xy X Y  [--button left|middle|right] [--mod Shift,Control] [--double]
  browser tap SELECTOR | --xy X Y   a finger's tap (touch events, then the click they make): only
                                    in a browser started with --phone
  browser select SELECTOR VALUE...  pick a <select>'s option(s), by value or label
  browser fill SELECTOR TEXT | --file PATH
                                    set a field's text (Playwright's fill: clears it, then sets
                                    TEXT at once, firing input); '' empties it. --file takes the
                                    text from PATH as it is (a PEM, any length; - is stdin)
  browser download SELECTOR [PATH] [--timeout S]
                                    click and save the download it starts; PATH is a file or a
                                    directory (default: $HARNESS_EVIDENCE or .harness/downloads);
                                    prints the path and the name the page suggested
  browser axe [--selector SEL] [--json]
                                    axe-core's WCAG 2.2 AA and best-practice violations (the e2e
                                    suite's AXE_TAGS) in the page or SEL; exits 1 when there are any
  browser overflow [--width W]... [--base URL] [--view V]... [--timeout S] [--here] [--json]
                                    what scrolls sideways or overflows on every route of the app
                                    (routes.ts's views), at each width (default 1280, 1024, 768):
                                    the page, and each box that clips, scrolls or reaches past the
                                    window, by its test id. Visits them in a context of its own with
                                    the current page's cookies, on the current page's server or
                                    URL's (as an admin on \`just dev-ssh\`; the people's pages on
                                    \`just dev-login\`, as frank; sign-in's signed out). --here:
                                    the current page as it is; --json: what it measured, as JSON.
                                    Exits 1 for an overflow (✗)
  browser move X Y | down [--button B] | up [--button B]
  browser drag X1 Y1 X2 Y2 [--mod Shift] [--steps N]
  browser wheel DX DY [--xy X Y]
  browser type TEXT [--delay MS]    key by key, as typing
  browser press KEY...              Playwright key names: Enter Escape Control+C ArrowUp F10
  browser insert TEXT               as an IME commit or paste
  browser eval EXPR                 a JavaScript expression in the page; prints the result
  browser wait EXPR [--timeout S]   until EXPR is truthy
  browser wait-text TEXT [--selector SEL] [--timeout S]
  browser text [SELECTOR]           the element's visible text (default: body)
  browser console [--clear]         console messages and page errors since start
  browser resize W H                resize the window (headed Chromium: refused under its
                                    500 px minimum) or the page (headless, and Firefox)
  browser screen-xy X Y             page coordinates -> desk screen coordinates
  browser term-cell COL ROW [--screen]  centre of a Salsa terminal cell (0-based), in page
                                    coordinates, or desk screen coordinates with --screen
  browser webauthn add              a virtual passkey authenticator for the current page (CTAP2,
                                    internal, resident keys, user verification, always approves);
                                    prints its id. It lasts for the page, across navigations
  browser webauthn credentials      the current page's authenticators' credentials, as JSON:
                                    rpId, isResidentCredential and signCount

\`browser COMMAND --help\` (or -h, anywhere before a \`--\`) prints that command's lines here. A
command typed wrong (a flag it doesn't take, a flag with no value) fails with exit 2, and the
browser and its pages stay as they were. After \`--\`, every argument is the command's as typed.

SELECTOR is a Playwright selector: 'text=dev-ssh', 'data-testid=terminal', or CSS.
Coordinates are CSS pixels from the page's top left. The device scale factor is --scale's (1 by
default). --size and resize are in CSS pixels, so a headed window at --scale N covers N times as
many desk pixels: start the desk N times as large. screen-xy and term-cell --screen give desk
pixels (CSS pixels times N). Headless at a scale other than 1 runs without viewport emulation, so
the ratio is real.`;

/** What a phone's browser is (--phone), less its screen: a mobile Chromium's user agent (so the
 * page's `<meta name="viewport">` is honoured), touch, and overlay scrollbars. As the e2e suite's
 * app-phone.spec.ts. */
const PHONE = {
  isMobile: true,
  hasTouch: true,
  userAgent: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36',
};

function fail(message, code = 1) {
  process.stderr.write(`browser: ${message}\n`);
  process.exit(code);
}

function readState() {
  try {
    const s = JSON.parse(fs.readFileSync(STATE, 'utf8'));
    process.kill(s.pid, 0);
    return s;
  } catch {
    return null;
  }
}

function deskState() {
  try {
    const s = JSON.parse(fs.readFileSync(path.join(STATE_DIR, 'desk.json'), 'utf8'));
    process.kill(s.pid, 0);
    return s;
  } catch {
    return null;
  }
}

/** A command typed wrong (a flag it doesn't take, a flag with no value, an argument missing): the
 * command fails with exit 2, and the browser and its pages stay as they were. */
class UsageError extends Error {}

// Each command's --flags: its switches, and the flags that take a value. A command missing here
// takes none, and gets its arguments as typed (eval's expression, press's keys).
const FLAGS = {
  start: { switches: ['headless', 'firefox', 'push', 'phone'], values: ['size', 'scale', 'grant', 'resolve', 'node', 'ca'] },
  open: { switches: ['new', 'private', 'strict-tls'] },
  theme: { values: ['timeout'] },
  screenshot: { switches: ['full'], values: ['selector'] },
  click: { switches: ['double'], values: ['xy', 'button', 'mod'] },
  tap: { values: ['xy'] },
  select: {},
  fill: { values: ['file'] },
  download: { values: ['timeout'] },
  axe: { switches: ['json'], values: ['selector'] },
  overflow: { switches: ['here', 'json'], values: ['width', 'base', 'view', 'timeout'] },
  down: { values: ['button'] },
  up: { values: ['button'] },
  drag: { values: ['mod', 'steps'] },
  wheel: { values: ['xy'] },
  type: { values: ['delay'] },
  wait: { values: ['timeout'] },
  'wait-text': { values: ['selector', 'timeout'] },
  console: { switches: ['clear'] },
  'term-cell': { switches: ['screen'] },
};

/** Splits `cmd`'s argv into positionals and --flags (FLAGS says which take a value); after `--`,
 * all are positionals. A flag `cmd` doesn't take, or one with no value, throws a UsageError. */
function parse(cmd, argv) {
  const { switches = [], values = [] } = FLAGS[cmd] ?? {};
  const pos = [];
  const opts = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--') {
      pos.push(...argv.slice(i + 1));
      break;
    }
    if (arg.startsWith('--') && arg.length > 2) {
      const name = arg.slice(2);
      if (switches.includes(name)) opts[name] = true;
      else if (!values.includes(name)) {
        const takes = [...switches, ...values].map((f) => `--${f}`).join(', ');
        throw new UsageError(
          `${cmd} takes no --${name} (${takes ? `its flags: ${takes}` : 'it takes no flags'}; ` +
            `put \`--\` before an argument that starts with --). \`browser ${cmd} --help\` says what it takes`,
        );
      } else if (i + 1 < argv.length) opts[name] = argv[++i];
      else throw new UsageError(`${cmd}: --${name} needs a value. \`browser ${cmd} --help\` says what it takes`);
    } else {
      pos.push(arg);
    }
  }
  return { pos, opts };
}

/** Whether argv asks for help: --help or -h anywhere before a `--`. */
function wantsHelp(argv) {
  const end = argv.indexOf('--');
  return (end < 0 ? argv : argv.slice(0, end)).some((a) => a === '--help' || a === '-h');
}

// --- client --------------------------------------------------------------------------------------

/** USAGE's commands, each line `  browser NAME…` with the lines indented under it: the command
 * names it gives (the ones after a `|` too) and its lines. */
const BLOCKS = USAGE.split('\n').reduce((blocks, line) => {
  const head = /^ {2}browser ([^\n]*)/.exec(line);
  if (head) {
    const names = head[1].split(/ {2,}/)[0].split(' | ').map((part) => part.trim().split(' ')[0]).filter((name) => /^[a-z]/.test(name));
    blocks.push({ names, lines: [line], open: true });
  } else if (blocks.length && blocks.at(-1).open && /^ {3,}\S/.test(line)) {
    blocks.at(-1).lines.push(line);
  } else if (blocks.length) {
    blocks.at(-1).open = false;
  }
  return blocks;
}, []);

/** The commands USAGE lists. */
const COMMANDS = [...new Set(BLOCKS.flatMap((b) => b.names))];

/** What `browser CMD --help` prints: CMD's lines of USAGE. */
function usageOf(cmd) {
  const lines = BLOCKS.filter((b) => b.names.includes(cmd)).flatMap((b) => b.lines);
  return `${lines.join('\n')}\n\n\`browser --help\` lists every command, and says what SELECTOR and the coordinates are.`;
}

/** What an unknown command is told: short, so that it shows in a chain of commands' output. */
function unknown(cmd) {
  return `no command ${cmd}. The commands: ${COMMANDS.join(', ')} (browser --help says what each takes)`;
}

async function request(cmd, argv) {
  const s = readState();
  // A mistyped command fails the same with no browser running (a running one knows its own).
  if (s === null && !COMMANDS.includes(cmd)) fail(unknown(cmd));
  if (s === null) fail('no browser is running. Start one with `browser start`.');
  // The caller's directory: a PATH argument is relative to it, not to where the daemon started.
  // `fill --file -`: the text is this process's stdin, which the daemon can't read.
  const stdin = cmd === 'fill' && parse(cmd, argv).opts.file === '-' ? fs.readFileSync(0, 'utf8') : undefined;
  const body = JSON.stringify({ cmd, argv, cwd: process.cwd(), stdin });
  const reply = await new Promise((resolve, reject) => {
    const req = http.request(
      { host: '127.0.0.1', port: s.port, method: 'POST', path: '/', headers: { 'content-type': 'application/json' } },
      (res) => {
        let data = '';
        res.setEncoding('utf8');
        res.on('data', (chunk) => (data += chunk));
        res.on('end', () => resolve(data));
      },
    );
    req.on('error', reject);
    req.end(body);
  }).catch((e) => fail(`the browser daemon didn't answer: ${e.message}`));
  const { ok, result, error, code, pid } = JSON.parse(reply);
  if (!ok) fail(error, code || 1);
  if (cmd === 'stop') await ended(pid ?? s.pid);
  if (result !== undefined && result !== null && result !== '') {
    process.stdout.write((typeof result === 'string' ? result : JSON.stringify(result, null, 2)) + '\n');
  }
  // A command that worked but found something (axe's violations) exits non-zero.
  if (code) process.exitCode = code;
}

/** Waits until the daemon `pid` has exited (its browser closed): a `browser start` after `browser
 * stop` then starts a new one. */
async function ended(pid) {
  const deadline = Date.now() + 30_000;
  for (;;) {
    try {
      process.kill(pid, 0);
      // An exited daemon whose parent hasn't reaped it yet (a zombie) has ended too.
      if (/^\d+ \(.*\) Z/.test(fs.readFileSync(`/proc/${pid}/stat`, 'utf8'))) return;
    } catch {
      return;
    }
    if (Date.now() > deadline) fail(`the browser daemon (pid ${pid}) hasn't exited within 30 s of \`browser stop\`; its log: ${path.join(STATE_DIR, 'browser.log')}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

async function start(argv) {
  const running = readState();
  if (running !== null) {
    console.log(`Already running (${running.headed ? `headed on DISPLAY=:${running.display}` : 'headless'}).`);
    return;
  }
  fs.mkdirSync(STATE_DIR, { recursive: true });
  const log = fs.openSync(path.join(STATE_DIR, 'browser.log'), 'w');
  const child = spawn(process.execPath, [fileURLToPath(import.meta.url), 'serve', ...argv], {
    detached: true,
    stdio: ['ignore', log, log],
  });
  child.unref();
  for (let i = 0; i < 300; i++) {
    await new Promise((r) => setTimeout(r, 100));
    const s = readState();
    if (s !== null) {
      console.log(
        `Browser started (${s.browser === 'firefox' ? 'Firefox, ' : ''}${s.headed ? `headed on DISPLAY=:${s.display}` : 'headless'}, ${s.size}). ` +
          `Console and errors: browser console. Log: ${path.join(STATE_DIR, 'browser.log')}` +
          (s.push ? `\nPush service: ${s.push}: list it in the server's [notify] push_services.` : ''),
      );
      return;
    }
    if (child.exitCode !== null) break;
  }
  // The daemon's own refusal (a --size that is no size), where the command was typed.
  const said = fs.readFileSync(path.join(STATE_DIR, 'browser.log'), 'utf8').match(/^browser: (.*)$/m)?.[1];
  fail(`the browser didn't start${said ? `: ${said}` : ''}; see ${path.join(STATE_DIR, 'browser.log')}`);
}

// --- daemon --------------------------------------------------------------------------------------

function playwright() {
  const require = createRequire(path.join(ROOT, 'web', 'package.json'));
  try {
    return require('playwright-core');
  } catch {
    fail('Playwright is missing. Run `just web-install` (npm ci in web/) first.');
  }
}

/** The command's result, and the exit code its client gives (axe's violations: 1). */
class Outcome {
  constructor(result, code) {
    this.result = result;
    this.code = code;
  }
}

/** The AXE_TAGS of the e2e suite (web/tests/e2e/app-helpers.ts), read so that the two agree. */
function axeTags() {
  const file = path.join(ROOT, 'web', 'tests', 'e2e', 'app-helpers.ts');
  const m = /export const AXE_TAGS\s*=\s*\[([^\]]*)\]/.exec(fs.readFileSync(file, 'utf8'));
  const tags = m ? [...m[1].matchAll(/'([^']+)'|"([^"]+)"/g)].map((t) => t[1] ?? t[2]) : [];
  if (tags.length === 0) throw new Error(`no AXE_TAGS list in ${file}`);
  return tags;
}

let axeScript;
function axeSource() {
  if (axeScript === undefined) {
    const require = createRequire(path.join(ROOT, 'web', 'package.json'));
    try {
      axeScript = fs.readFileSync(require.resolve('axe-core/axe.min.js'), 'utf8');
    } catch {
      throw new Error('axe-core is missing from web/node_modules. Run `just web-install` first.');
    }
  }
  return axeScript;
}

/** The app's theme key (THEME_KEY in web/app/src/theme.ts), read so that the two agree. */
function themeKey() {
  const file = path.join(ROOT, 'web', 'app', 'src', 'theme.ts');
  const m = /export const THEME_KEY\s*=\s*'([^']+)'/.exec(fs.readFileSync(file, 'utf8'));
  if (!m) throw new Error(`no THEME_KEY in ${file}`);
  return m[1];
}

let overflowModule;
/** The terminal target of `just dev-ssh` and `just dev-login` that the routes with a target name. */
const TARGET = 'dev-ssh';
/** web/tests/e2e/app-overflow-helpers.ts (the routes, and what the page holds), which Node runs
 * with its types stripped: the e2e suite's app-overflow.spec.ts runs the same. */
async function overflowHelpers() {
  overflowModule ??= await import(pathToFileURL(path.join(ROOT, 'web', 'tests', 'e2e', 'app-overflow-helpers.ts')).href);
  return overflowModule;
}

/** `shown` when the page `p` shows its view (one of the test ids `ready` names, `a|b`, with nothing
 * loading: the helpers' `settled`) within `timeout` ms; else why not. */
async function shownBy(p, ready, timeout) {
  const { settled } = await overflowHelpers();
  const deadline = Date.now() + timeout;
  for (;;) {
    const shown = await p.evaluate(settled, ready.split('|')).catch(() => null);
    if (shown === 'app-not-found') return 'app-not-found: no such thing, or not this person\'s to use';
    if (shown !== null) return shown;
    if (Date.now() >= deadline) return `no ${ready} in ${timeout / 1000} s`;
    await new Promise((r) => setTimeout(r, 100));
  }
}

function evidencePath(given, prefix, cwd = process.cwd()) {
  if (given) return path.resolve(cwd, given);
  const dir = process.env.HARNESS_EVIDENCE || path.join(STATE_DIR, 'shots');
  fs.mkdirSync(dir, { recursive: true });
  const t = new Date().toISOString().replace(/[-:]/g, '').replace('T', '-').slice(0, 15);
  return path.join(dir, `${prefix}-${t}-${String(Date.now() % 1000).padStart(3, '0')}.png`);
}

/** Starts tools/harness/push-service: its child, URL and the prefs Firefox needs. */
async function pushService() {
  const log = path.join(STATE_DIR, 'push-service.log');
  const child = spawn('python3', ['-I', path.join(HERE, 'push-service'), '--json', '--log', log, '--parent', String(process.pid)], { stdio: ['ignore', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout });
  const line = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('the push service wrote no line within 20 s')), 20_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`the push service exited (${code})`)));
  });
  lines.on('line', () => {});
  const started = JSON.parse(line);
  return { child, url: started.url, prefs: started.prefs, log };
}

async function serve(argv) {
  let opts;
  try {
    ({ opts } = parse('start', argv));
  } catch (e) {
    fail(e.message, 2);
  }
  if (opts.push && !opts.firefox) fail('--push needs --firefox: Chromium has no push service here');
  if (opts.firefox && (opts.scale || opts.resolve || opts.grant || opts.phone || opts.node || opts.ca)) fail('--firefox takes no --scale, --resolve, --node, --grant, --phone or --ca');
  if (opts.node) {
    // cluster-nodes: the login cluster's node I, reached at the public URL on its own port.
    const where = spawnSync('python3', ['-I', path.join(HERE, 'cluster'), 'where', '--login', opts.node], { encoding: 'utf8' });
    if (where.status !== 0) fail(`--node ${opts.node}: ${(where.stderr || '').trim()} (a dev cluster's node I needs no --node: open its URL, tools/harness/cluster where I)`);
    const at = JSON.parse(where.stdout);
    if (!at.resolve) fail(`--node ${opts.node}: the front is the public URL itself: start with no --node`);
    opts.resolve = opts.resolve ? `${opts.resolve},${at.resolve}` : at.resolve;
  }
  const [width, height] = (opts.size || (opts.phone ? '360x740' : '1280x800')).split('x').map(Number);
  if (!/^\d+x\d+$/.test(opts.size || '1x1') || !(width >= 1 && height >= 1 && width <= 9000 && height <= 9000)) {
    fail(`--size takes WxH, whole CSS pixels from 1 to 9000, not ${opts.size}`);
  }
  const scale = Number(opts.scale ?? (opts.phone ? 2 : 1));
  if (!Number.isFinite(scale) || scale < 1 || scale > 3) fail(`--scale takes a number from 1 to 3, not ${opts.scale}`);
  const desk = opts.headless ? null : deskState();
  const headed = desk !== null;
  // A real device scale factor: no viewport emulation, the window's own size. A phone
  // is emulated, headed too: its screen, ratio and touch are the context's.
  const realWindow = !opts.phone && (headed || scale !== 1);
  const env = { ...process.env };
  // Never open a window on the user's own desktop: X11 on the desk display, or headless.
  delete env.WAYLAND_DISPLAY;
  if (headed) env.DISPLAY = `:${desk.display}`;
  else delete env.DISPLAY;
  // A headed Chromium makes its singleton socket in a directory under TMPDIR, and fails ("Socket
  // path too long") when that path is over a Unix socket's 107 bytes: a check's TMPDIR is that
  // deep. It gets a short one of its own then, removed when it ends.
  let shortTmp = null;
  if (headed && !opts.firefox && path.join(os.tmpdir(), 'org.chromium.Chromium.XXXXXX', 'SingletonSocket').length > 107) {
    shortTmp = fs.mkdtempSync('/tmp/harness-browser-');
    env.TMPDIR = shortTmp;
  }
  // --ca: a home of the browser's own, whose NSS database trusts FILE's certificates as roots.
  let caHome = null;
  if (opts.ca) {
    const pems = fs.readFileSync(opts.ca, 'utf8').match(/-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/g);
    if (!pems) fail(`--ca ${opts.ca} holds no PEM certificate`);
    caHome = fs.mkdtempSync(path.join(os.tmpdir(), 'harness-browser-home-'));
    const db = path.join(caHome, '.pki', 'nssdb');
    fs.mkdirSync(db, { recursive: true });
    const certutil = (args, input) => {
      const r = spawnSync('certutil', ['-d', `sql:${db}`, ...args], { encoding: 'utf8', input });
      if (r.error || r.status !== 0) fail(`--ca: certutil ${args.join(' ')}: ${r.error?.message ?? r.stderr.trim()} (certutil is the dev shell's: nix develop)`);
    };
    certutil(['-N', '--empty-password']);
    pems.forEach((pem, i) => certutil(['-A', '-n', `harness-ca-${i}`, '-t', 'C,,', '-a'], pem + '\n'));
    env.HOME = caHome;
  }
  const removeShortTmp = () => {
    for (const dir of [shortTmp, caHome]) if (dir) fs.rmSync(dir, { recursive: true, force: true });
  };
  const { chromium, firefox } = playwright();
  const push = opts.push ? await pushService() : null;
  const args = opts.firefox || opts.phone ? [] : [`--force-device-scale-factor=${scale}`];
  if (!opts.firefox) {
    const rules = (opts.resolve ? opts.resolve.split(',') : []).map((rule) => {
      const [host, addr] = rule.split('=');
      if (!host || !addr) fail(`--resolve takes HOST=ADDR[,HOST=ADDR...], not ${opts.resolve}`);
      return `MAP ${host} ${addr}`;
    });
    // `just dev-cluster --urls`' nodes' own URLs, `nI.localhost`: Chromium resolves a
    // name under localhost to ::1 too, which its QUIC (WebTransport) tries alone, and the nodes
    // listen on 127.0.0.1.
    rules.push('MAP *.localhost 127.0.0.1');
    args.push(`--host-resolver-rules=${rules.join(', ')}`);
  }
  if (opts.firefox) {
    // Firefox's window is the viewport's size plus its own chrome.
  } else if (headed) args.push('--ozone-platform=x11', '--window-position=0,0', `--window-size=${width},${height}`);
  else if (realWindow) args.push(`--window-size=${width},${height}`);
  const firefoxMedia = opts.firefox && headed ? firefoxDesktopMode(env) : null;
  const browser = opts.firefox
    ? await firefox.launch({
        headless: !headed,
        // Headed, in the page's desktop mode (WebGL2 and H.264), so that an RDP desktop opens:
        // firefox-media.mjs. Headless Firefox has no GL at all.
        env: firefoxMedia?.env ?? env,
        // agent-notify: the push service stand-in's prefs, and notifications allowed (no prompt).
        firefoxUserPrefs: {
          ...(push ? { ...push.prefs, 'permissions.default.desktop-notification': 1 } : {}),
          ...(firefoxMedia?.prefs ?? {}),
        },
      })
    : await chromium.launch({
        headless: !headed,
        env,
        args,
        // Scrollbars take room headless too, as a person's Chromium draws them on Linux (and
        // Windows): Playwright's headless default hides them, and with it what a scrollbar does to a
        // layout. A headed Chromium never had the switch.
        ignoreDefaultArgs: ['--hide-scrollbars'],
        ...(process.env.SALSA_CHROMIUM ? { executablePath: process.env.SALSA_CHROMIUM } : {}),
      });
  // A Firefox context denies what it isn't granted, whatever the prefs: --push grants notifications.
  const grants = opts.firefox ? (push ? ['notifications'] : []) : ['clipboard-write', ...(opts.grant ? opts.grant.split(',') : [])];
  const contextOptions = {
    ignoreHTTPSErrors: true,
    viewport: realWindow && !opts.firefox ? null : { width, height },
    permissions: grants,
    ...(opts.phone ? { ...PHONE, screen: { width, height }, deviceScaleFactor: scale } : {}),
  };
  // The app's test hook (web/tests/test-hook.ts, which the app doesn't carry) in each page of each
  // context, from its start: `browser eval '__salsaAppTest.of()…'` and term-cell read it.
  const hookScript = (await import(pathToFileURL(path.join(ROOT, 'web', 'scripts', 'test-hook-script.ts')).href)).testHookScript();
  const newContext = async (options) => {
    const ctx = await browser.newContext(options);
    await ctx.addInitScript({ content: hookScript });
    return ctx;
  };
  const context = await newContext(contextOptions);
  // The contexts other than the first, and what `pages` calls them.
  const kinds = new Map();
  const pages = [];
  const logs = [];
  let current = 0;
  const note = (page, type, text) => {
    logs.push({ t: new Date().toISOString(), page: pages.indexOf(page), type, text });
    if (logs.length > 5000) logs.shift();
  };
  const track = (page) => {
    pages.push(page);
    page.on('console', (m) => note(page, m.type(), m.text()));
    page.on('pageerror', (e) => note(page, 'pageerror', String(e)));
    page.on('crash', () => note(page, 'crash', 'the page crashed'));
    page.on('close', () => note(page, 'close', 'the page closed'));
  };
  // Pages opened any way (newPage, window.open, a target=_blank link) are tracked once, here, in
  // the first context and in each private one.
  const watch = (ctx) =>
    ctx.on('page', (page) => {
      if (!pages.includes(page)) track(page);
    });
  watch(context);
  const first = await context.newPage();
  if (!pages.includes(first)) track(first);

  const page = () => {
    const p = pages[current];
    if (!p || p.isClosed()) throw new Error(`page ${current} is closed; \`browser pages\` lists the open ones`);
    return p;
  };
  const num = (v, what) => {
    const n = Number(v);
    if (!Number.isFinite(n)) throw new Error(`${what} must be a number (got ${v})`);
    return n;
  };
  const modifiers = (spec) => (spec ? spec.split(',').map((m) => m.trim()) : []);
  const withMods = async (p, spec, fn) => {
    const mods = modifiers(spec);
    for (const m of mods) await p.keyboard.down(m);
    try {
      await fn();
    } finally {
      for (const m of mods.reverse()) await p.keyboard.up(m);
    }
  };
  const geometry = (p) =>
    p.evaluate(() => ({
      sx: window.screenX,
      sy: window.screenY,
      ow: window.outerWidth,
      oh: window.outerHeight,
      iw: window.innerWidth,
      ih: window.innerHeight,
      // Firefox's own answer to where the page is on the screen (Chromium has none).
      mx: window.mozInnerScreenX,
      my: window.mozInnerScreenY,
    }));
  // Each page's WebAuthn CDP session and its virtual authenticators. The session stays open:
  // detaching it removes them.
  const webauthn = new Map();
  const toScreen = async (p, x, y) => {
    const g = await geometry(p);
    // The window's geometry is in CSS pixels; the desk's are device pixels, `scale` to one.
    // Firefox says where its page is: its frame isn't the same on both sides, and the page is
    // narrower than the window under its minimum width.
    if (typeof g.mx === 'number') return [Math.round((g.mx + x) * scale), Math.round((g.my + y) * scale)];
    return [Math.round((g.sx + (g.ow - g.iw) / 2 + x) * scale), Math.round((g.sy + (g.oh - g.ih) + y) * scale)];
  };

  const commands = {
    async open(a) {
      const { pos, opts: o } = parse('open', a);
      const strict = Boolean(o['strict-tls']);
      if (!pos[0] || ((o.private || strict) && !o.new)) {
        throw new UsageError('usage: browser open URL [--new [--private] [--strict-tls]]');
      }
      let ctx = context;
      if (o.private || strict) {
        // --strict-tls: a context of its own that keeps Chromium's certificate checks, so a page
        // that needs a trusted certificate (WebAuthn does) shows that it doesn't have one.
        ctx = await newContext({ ...contextOptions, ignoreHTTPSErrors: !strict });
        kinds.set(ctx, strict ? 'strict TLS' : 'private');
        watch(ctx);
      }
      const p = o.new ? await ctx.newPage() : page();
      if (o.new) {
        if (!pages.includes(p)) track(p);
        current = pages.indexOf(p);
      }
      try {
        await p.goto(pos[0], { waitUntil: 'load' });
      } catch (e) {
        const cert = /net::ERR_CERT_[A-Z_]+/.exec(String(e?.message));
        if (cert && kinds.get(p.context()) === 'strict TLS') {
          throw new Error(`page ${current}: the browser refused ${pos[0]}'s certificate (${cert[0]}); the page stays open on Chromium's warning`);
        }
        throw e;
      }
      return `page ${current}: ${p.url()} · ${await p.title()}`;
    },
    async cookies(a) {
      const [verb, ...names] = a;
      if ((verb !== undefined && verb !== 'clear') || (verb === undefined && names.length)) {
        throw new UsageError('usage: browser cookies [clear [NAME...]] (the current page\'s context\'s)');
      }
      const ctx = page().context();
      if (verb === 'clear') {
        const had = new Set((await ctx.cookies()).map((c) => c.name));
        const gone = names.length ? names : [...had];
        const missing = names.filter((n) => !had.has(n));
        if (missing.length) throw new Error(`page ${current}: no cookie ${missing.join(', ')} (its cookies: ${[...had].join(', ') || 'none'})`);
        if (names.length) for (const name of names) await ctx.clearCookies({ name });
        else await ctx.clearCookies();
        return `page ${current}: removed ${gone.length ? gone.join(', ') : 'no cookies (there were none)'}`;
      }
      const all = await ctx.cookies();
      return all.length ? all.map((c) => `${c.name}\t${c.domain}${c.path}${c.httpOnly ? '\thttpOnly' : ''}`).join('\n') : `page ${current}: no cookies`;
    },
    async reload(a) {
      if (a.length) throw new UsageError('usage: browser reload (the current page; `browser page N` picks another first)');
      const p = page();
      await p.reload({ waitUntil: 'load' });
      return `page ${current}: reloaded ${p.url()} · ${await p.title()}`;
    },
    async theme(a) {
      const { pos, opts: o } = parse('theme', a);
      const choice = pos[0];
      const timeout = Number(o.timeout ?? 10);
      if (pos.length !== 1 || !['light', 'dark', 'system'].includes(choice) || !(timeout > 0) || Object.keys(o).some((k) => k !== 'timeout')) {
        throw new UsageError(`usage: browser theme light|dark|system [--timeout S] (got ${a.length ? a.join(' ') : 'nothing'})`);
      }
      const p = page();
      const key = themeKey();
      // Kept where the user's menu keeps it, then the page loaded again: the app reads it before
      // its first render, so the theme is there from the start, as withTheme's init script has it.
      // Not an init script here: it would undo a later choice in the menu at each load.
      try {
        await p.evaluate(([k, c]) => (c === 'system' ? localStorage.removeItem(k) : localStorage.setItem(k, c)), [key, choice]);
      } catch (e) {
        const why = String(e?.message ?? e).split('\n')[0].replace(/^page\.evaluate: /, '').replace(/\.+$/, '');
        throw new Error(`page ${current} (${p.url()}) can't keep a theme: ${why}. Open the app first`);
      }
      await p.reload({ waitUntil: 'load' });
      // The theme shown, and no CSS transition still running (axe straight after one reads colours
      // half-way: app-recent-targets).
      const state = () =>
        p.evaluate((c) => {
          const system = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
          return {
            want: c === 'system' ? system : c,
            shown: document.documentElement.dataset.theme ?? null,
            system,
            moving: document.getAnimations().filter((x) => x instanceof CSSTransition).length,
          };
        }, choice);
      try {
        await p.waitForFunction(
          (c) => {
            const want = c === 'system' ? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : c;
            return document.documentElement.dataset.theme === want && !document.getAnimations().some((x) => x instanceof CSSTransition);
          },
          choice,
          { timeout: timeout * 1000, polling: 'raf' },
        );
      } catch {
        const s = await state();
        if (s.shown !== s.want) {
          throw new Error(
            `page ${current} (${p.url()}) kept ${choice} but shows ${s.shown === null ? 'no theme (no data-theme on <html>: is it the app?)' : s.shown}, not ${s.want}, ${timeout} s after its load`,
          );
        }
        throw new Error(`page ${current} (${p.url()}) shows ${s.shown}, but ${s.moving} transition(s) still run ${timeout} s after its load`);
      }
      const s = await state();
      const kept = choice === 'system' ? `system, the browser's ${s.system}` : choice;
      return `page ${current}: theme ${s.shown} (kept: ${kept}) · ${p.url()}`;
    },
    async pages() {
      const out = [];
      for (const [i, p] of pages.entries()) {
        if (p.isClosed()) continue;
        const own = kinds.has(p.context()) ? `  (${kinds.get(p.context())})` : '';
        out.push(`${i === current ? '*' : ' '} ${i}  ${p.url()}  ${await p.title()}${own}`);
      }
      return out.join('\n');
    },
    async page(a) {
      const i = num(a[0], 'N');
      if (!pages[i] || pages[i].isClosed()) throw new Error(`no open page ${i}`);
      current = i;
      await pages[i].bringToFront();
      return `page ${i}: ${pages[i].url()}`;
    },
    async close(a) {
      const i = a[0] === undefined ? current : num(a[0], 'N');
      if (!pages[i] || pages[i].isClosed()) throw new Error(`no open page ${i}`);
      await pages[i].close();
      const open = pages.findIndex((p) => !p.isClosed());
      if (open >= 0) current = open;
      return `closed page ${i}`;
    },
    async screenshot(a, cwd) {
      const { pos, opts: o } = parse('screenshot', a);
      const file = evidencePath(pos[0], 'page', cwd);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      if (o.selector) await page().locator(o.selector).first().screenshot({ path: file });
      else await page().screenshot({ path: file, fullPage: Boolean(o.full) });
      return file;
    },
    async click(a) {
      const { pos, opts: o } = parse('click', a);
      const p = page();
      const button = o.button || 'left';
      const clickCount = o.double ? 2 : 1;
      if (o.xy !== undefined) {
        const x = num(o.xy, 'X');
        const y = num(pos[0], 'Y');
        await withMods(p, o.mod, () => p.mouse.click(x, y, { button, clickCount }));
        return `clicked ${x},${y}`;
      }
      if (!pos[0]) throw new UsageError('usage: browser click SELECTOR | --xy X Y');
      await p.locator(pos[0]).first().click({ button, clickCount, modifiers: modifiers(o.mod), timeout: 10_000 });
      return `clicked ${pos[0]}`;
    },
    async tap(a) {
      const { pos, opts: o } = parse('tap', a);
      if (!opts.phone) throw new Error('tap needs a phone: `browser stop`, then `browser start --phone`');
      const p = page();
      if (o.xy !== undefined) {
        const x = num(o.xy, 'X');
        const y = num(pos[0], 'Y');
        await p.touchscreen.tap(x, y);
        return `tapped ${x},${y}`;
      }
      if (!pos[0]) throw new UsageError('usage: browser tap SELECTOR | --xy X Y');
      await p.locator(pos[0]).first().tap({ timeout: 10_000 });
      return `tapped ${pos[0]}`;
    },
    async select(a) {
      const { pos } = parse('select', a);
      if (pos.length < 2) throw new UsageError('usage: browser select SELECTOR VALUE...');
      const select = page().locator(pos[0]).first();
      await select.waitFor({ timeout: 10_000 });
      const options = await select.evaluate((el) => (el instanceof HTMLSelectElement ? [...el.options].map((o) => [o.value, o.label]) : null));
      if (options === null) throw new Error(`${pos[0]} is not a <select>`);
      // Playwright matches each VALUE to an option's value or its label. A missing one fails now,
      // where selectOption would wait for it.
      const missing = pos.slice(1).filter((v) => !options.some(([value, label]) => v === value || v === label));
      if (missing.length > 0) {
        throw new Error(`${pos[0]} has no option ${missing.join(', ')}; its options (value: label): ${options.map(([v, l]) => `${v}: ${l}`).join(' · ')}`);
      }
      const chosen = await select.selectOption(pos.slice(1), { timeout: 10_000 });
      return `selected ${chosen.join(', ')} in ${pos[0]}`;
    },
    async fill(a, cwd, stdin) {
      const { pos, opts: o } = parse('fill', a);
      // --file: a PATH is read here, relative to the caller's directory; `-` is the caller's stdin,
      // which the client sent. Either way no argument holds the text, so its length has no limit.
      if (o.file !== undefined) {
        if (pos.length !== 1) throw new UsageError("usage: browser fill SELECTOR --file PATH (the text is the file's: no TEXT beside it)");
        if (o.file === '-') pos.push(stdin ?? '');
        else {
          try {
            pos.push(fs.readFileSync(path.resolve(cwd, o.file), 'utf8'));
          } catch (e) {
            throw new Error(`fill: can't read ${o.file}: ${e.code ?? e.message}`);
          }
        }
      }
      if (pos.length !== 2) throw new UsageError("usage: browser fill SELECTOR TEXT ('' empties the field) | --file PATH");
      await page().locator(pos[0]).first().fill(pos[1], { timeout: 10_000 });
      return `filled ${pos[0]} (${[...pos[1]].length} characters)`;
    },
    async download(a, cwd) {
      const { pos, opts: o } = parse('download', a);
      if (!pos[0]) throw new UsageError('usage: browser download SELECTOR [PATH] [--timeout S]');
      const p = page();
      const timeout = Number(o.timeout || 30) * 1000;
      const started = p.waitForEvent('download', { timeout });
      started.catch(() => {});
      await p.locator(pos[0]).first().click({ timeout: 10_000 });
      const dl = await started.catch(() => {
        throw new Error(`clicking ${pos[0]} started no download in ${timeout / 1000} s`);
      });
      const name = dl.suggestedFilename();
      // PATH is a file, or a directory (one that exists, or ends in /) to save the suggested name in.
      let file = pos[1] ? path.resolve(cwd, pos[1]) : path.join(process.env.HARNESS_EVIDENCE || path.join(STATE_DIR, 'downloads'), name);
      if (pos[1] && (pos[1].endsWith('/') || fs.statSync(file, { throwIfNoEntry: false })?.isDirectory())) {
        file = path.join(file, name);
      }
      fs.mkdirSync(path.dirname(file), { recursive: true });
      await dl.saveAs(file);
      const failure = await dl.failure();
      if (failure) throw new Error(`the download of ${name} failed: ${failure}`);
      return `${file}\nsuggested name: ${name}\nsize: ${fs.statSync(file).size} bytes`;
    },
    async axe(a) {
      const { opts: o } = parse('axe', a);
      const p = page();
      const tags = axeTags();
      // Injected as a script through CDP, which the page's CSP doesn't govern: an inline script
      // tag (addScriptTag) and eval would be blocked by Salsa's.
      if (!(await p.evaluate(() => 'axe' in window))) {
        const cdp = await p.context().newCDPSession(p);
        try {
          const { exceptionDetails } = await cdp.send('Runtime.evaluate', { expression: axeSource() });
          if (exceptionDetails) throw new Error(`axe-core didn't load: ${exceptionDetails.exception?.description ?? exceptionDetails.text}`);
        } finally {
          await cdp.detach().catch(() => {});
        }
      }
      const where = o.selector ? p.locator(o.selector).first() : p.locator(':root');
      // The top document only (iframes: false): axe would wait a minute for a frame without it.
      const violations = await where.evaluate(
        async (el, runTags) => {
          const result = await window.axe.run(el, {
            runOnly: { type: 'tag', values: runTags },
            resultTypes: ['violations'],
            iframes: false,
          });
          return result.violations.map((v) => ({
            id: v.id,
            impact: v.impact,
            help: v.help,
            helpUrl: v.helpUrl,
            nodes: v.nodes.map((n) => ({ target: n.target, failureSummary: n.failureSummary })),
          }));
        },
        tags,
        { timeout: 60_000 },
      );
      const code = violations.length > 0 ? 1 : 0;
      if (o.json) return new Outcome(JSON.stringify(violations, null, 2), code);
      if (violations.length === 0) return `no violations (${tags.join(', ')})`;
      const lines = [`${violations.length} rule(s) violated (${tags.join(', ')}):`];
      for (const v of violations) {
        lines.push(`${v.id} (${v.impact}): ${v.help}  ${v.helpUrl}`);
        for (const n of v.nodes) lines.push(`  ${JSON.stringify(n.target)}  ${(n.failureSummary ?? '').replace(/\s*\n\s*/g, ' / ')}`);
      }
      return new Outcome(lines.join('\n'), code);
    },
    async overflow(a) {
      const { pos, opts: o } = parse('overflow', a);
      if (pos.length) throw new UsageError(`browser overflow takes no ${pos[0]}: --width W, --base URL, --view V, --timeout S, --here, --json`);
      const ov = await overflowHelpers();
      // Every --width and --view, in order (parse keeps the last of a flag).
      const many = (flag) => a.flatMap((v, i) => (a[i - 1] === `--${flag}` ? [v] : []));
      if (o.here) {
        const m = await page().evaluate(ov.measure);
        const counted = m.found.filter((f) => ov.counts(f, m.width)).length;
        const lines = [`${page().url()} at ${m.width} px: ${counted ? `${counted} overflow(s)` : 'no overflow'}`, ...ov.describe(m).map((l) => `  ${l}`)];
        return new Outcome(o.json ? JSON.stringify(m, null, 2) : lines.join('\n'), counted ? 1 : 0);
      }
      const widths = (many('width').length ? many('width') : ['1280', '1024', '768']).map((w) => num(w, 'W'));
      const timeout = Number(o.timeout || 15) * 1000;
      const from = page();
      const base = new URL(o.base || from.url());
      if (!/^https?:$/.test(base.protocol)) throw new Error('open the app first (`browser open https://127.0.0.1:PORT/app/`), or give --base URL');
      // Contexts of their own, one with the current one's cookies and one with none (the views of
      // a person signed out): the person's page stays as it is, and the window's size is the
      // command's to set, headed or not.
      const own = { ...contextOptions, viewport: { width: widths[0], height: 800 }, reducedMotion: 'reduce' };
      const signedIn = await newContext({ ...own, storageState: await from.context().storageState() });
      const signedOut = await newContext(own);
      try {
        const pIn = await signedIn.newPage();
        const pOut = await signedOut.newPage();
        await pIn.goto(new URL(ov.BASE, base).href, { waitUntil: 'load' });
        const me = await pIn.evaluate(async () => {
          const r = await fetch('/api/v1/me', { credentials: 'same-origin' });
          return r.ok ? await r.json() : null;
        });
        const views = many('view');
        // A session to join, opened at the widest width (Samples, in the helpers, says why), and
        // kept open while the views are visited.
        let session = null;
        if (me !== null && (views.length === 0 || views.includes('join'))) {
          const pSession = await signedIn.newPage();
          await pSession.setViewportSize({ width: Math.max(...widths), height: 800 });
          await pSession.goto(new URL(ov.href({ view: 'session', target: TARGET }), base).href, { waitUntil: 'load' });
          if ((await shownBy(pSession, 'app-session-terminal', timeout)) === 'shown') {
            session = await pSession.evaluate(() => document.querySelector('[data-testid="app-session-terminal"]')?.status?.session ?? null);
          }
        }
        const all = ov.routeVisits({ target: TARGET, user: me?.id ?? 'u-000000000000000000000000', session });
        const unknownView = views.filter((v) => !all.some((r) => r.view === v));
        if (unknownView.length) throw new Error(`no view ${unknownView.join(', ')}: routes.ts's are ${all.map((r) => r.view).join(', ')}`);
        const out = [];
        const notShown = [];
        const json = [];
        let overflows = 0;
        let shownCount = 0;
        for (const { view, visit } of all) {
          if (views.length && !views.includes(view)) continue;
          const out1 = visit.who === 'signed-out';
          if (!out1 && me === null) {
            notShown.push(`${view} (signed out)`);
            continue;
          }
          if (view === 'join' && session === null) {
            notShown.push(`join (no session of ${TARGET}'s to join)`);
            continue;
          }
          // A `--dev` server's browser is no person, and it has no sign-in.
          if (me?.kind === 'dev' && visit.who !== 'admin') {
            notShown.push(`${view} (${out1 ? 'signed out' : 'a person'}, on \`just dev-login\`)`);
            continue;
          }
          const p = out1 ? pOut : pIn;
          const url = new URL(visit.path, base).href;
          const lines = [];
          let missed = null;
          // Each width is a page loaded at that width, with what it opens by default: a page
          // resized after it loaded is still settling (a terminal fits itself to its box later).
          for (const width of widths) {
            await p.setViewportSize({ width, height: 800 });
            await p.goto(url, { waitUntil: 'load' });
            const shown = await shownBy(p, visit.ready, timeout);
            const at = ov.viewAt(p.url());
            if (shown !== 'shown' || at !== view) {
              const where = visit.who === 'login' ? '; on `just dev-login`, as frank' : out1 ? '; signed out, on `just dev-login`' : '';
              missed = `${view} (${at !== view ? `the page went to ${new URL(p.url()).pathname}` : shown}${where})`;
              break;
            }
            await p.evaluate(ov.laidOut);
            const m = await p.evaluate(ov.measure);
            const counted = m.found.filter((f) => ov.counts(f, width)).length;
            overflows += counted;
            json.push({ view, path: visit.path, ...m });
            lines.push(`  ${width}  ${counted ? `${counted} overflow(s)` : 'ok'}`, ...ov.describe(m).map((l) => `    ${l}`));
          }
          if (missed !== null) {
            notShown.push(missed);
            continue;
          }
          shownCount += 1;
          out.push(`${visit.path} (${view}${out1 ? ', signed out' : ''})`, ...lines);
        }
        if (o.json) return new Outcome(JSON.stringify({ routes: json, notShown }, null, 2), overflows ? 1 : 0);
        if (notShown.length) out.push(`not shown here: ${notShown.join(' · ')}`);
        out.push(`${shownCount} route(s) at ${widths.join(', ')} px: ${overflows ? `${overflows} overflow(s) (✗)` : 'no overflow'}`);
        return new Outcome(out.join('\n'), overflows ? 1 : 0);
      } finally {
        await signedIn.close().catch(() => {});
        await signedOut.close().catch(() => {});
      }
    },
    async move(a) {
      await page().mouse.move(num(a[0], 'X'), num(a[1], 'Y'));
    },
    async down(a) {
      const { opts: o } = parse('down', a);
      await page().mouse.down({ button: o.button || 'left' });
    },
    async up(a) {
      const { opts: o } = parse('up', a);
      await page().mouse.up({ button: o.button || 'left' });
    },
    async drag(a) {
      const { pos, opts: o } = parse('drag', a);
      const [x1, y1, x2, y2] = pos.slice(0, 4).map((v) => num(v, 'a coordinate'));
      const p = page();
      await withMods(p, o.mod, async () => {
        await p.mouse.move(x1, y1);
        await p.mouse.down();
        await p.mouse.move(x2, y2, { steps: Number(o.steps || 12) });
        await p.mouse.up();
      });
      return `dragged ${x1},${y1} → ${x2},${y2}`;
    },
    async wheel(a) {
      const { pos, opts: o } = parse('wheel', a);
      const p = page();
      if (o.xy !== undefined) await p.mouse.move(num(o.xy, 'X'), num(pos[2], 'Y'));
      await p.mouse.wheel(num(pos[0], 'DX'), num(pos[1], 'DY'));
    },
    async type(a) {
      const { pos, opts: o } = parse('type', a);
      await page().keyboard.type(pos.join(' '), { delay: Number(o.delay || 20) });
    },
    async press(a) {
      for (const key of a) await page().keyboard.press(key);
    },
    async insert(a) {
      await page().keyboard.insertText(a.join(' '));
    },
    async eval(a) {
      const value = await page().evaluate(a.join(' '));
      return value === undefined ? 'undefined' : value;
    },
    async wait(a) {
      const { pos, opts: o } = parse('wait', a);
      // Polls evaluate() rather than waitForFunction(), which compiles the expression in the
      // page and so fails under a CSP without 'unsafe-eval' (Salsa's).
      const expr = pos.join(' ');
      const deadline = Date.now() + Number(o.timeout || 30) * 1000;
      for (;;) {
        // A navigation under the poll (a form submitted, a link followed) destroys the page's
        // context: that is "not yet", and the next poll reads the new page.
        const now = await page()
          .evaluate(expr)
          .catch((e) => {
            if (/Execution context was destroyed|navigat/i.test(String(e?.message ?? e))) return false;
            throw e;
          });
        if (now) return 'ok';
        if (Date.now() >= deadline) throw new Error(`timed out waiting for ${expr}`);
        await new Promise((r) => setTimeout(r, 100));
      }
    },
    async 'wait-text'(a) {
      const { pos, opts: o } = parse('wait-text', a);
      const where = page().locator(o.selector || 'body').first();
      const text = pos.join(' ');
      const deadline = Date.now() + Number(o.timeout || 30) * 1000;
      for (;;) {
        const now = await where.innerText({ timeout: 1000 }).catch(() => '');
        if (now.includes(text)) return 'ok';
        if (Date.now() > deadline) throw new Error(`timed out waiting for "${text}". The text is now:\n${now.slice(-1500)}`);
        await new Promise((r) => setTimeout(r, 150));
      }
    },
    async text(a) {
      return await page().locator(a[0] || 'body').first().innerText({ timeout: 10_000 });
    },
    async console(a) {
      const { opts: o } = parse('console', a);
      const out = logs.map((l) => `${l.t} [page ${l.page}] ${l.type}: ${l.text}`).join('\n');
      if (o.clear) logs.length = 0;
      return out || '(nothing logged)';
    },
    async resize(a) {
      const [w, h] = [Number(a[0]), Number(a[1])];
      if (a.length !== 2 || ![w, h].every((n) => Number.isInteger(n) && n >= 1 && n <= 9000)) {
        throw new UsageError(`usage: browser resize W H, whole CSS pixels from 1 to 9000 (got ${a.length ? a.join(' ') : 'nothing'})`);
      }
      const p = page();
      // Firefox has no CDP: its page is a viewport of the context's, headed too. A headed Firefox
      // sizes the page, and its window around it, but Juggler's wait for the page to take the size
      // never ends on the desk, though the page's own resize event fires. So the page's size says
      // when it is done, as the window's does below, and the wait is left to end with the page.
      if (!realWindow || opts.firefox) {
        const was = p.viewportSize();
        const set = p.setViewportSize({ width: w, height: h });
        set.catch(() => {});
        const deadline = Date.now() + 2000;
        for (;;) {
          const settled = await Promise.race([set.then(() => true), new Promise((r) => setTimeout(r, 50, false))]);
          const g = await geometry(p);
          if (g.iw === w && g.ih === h) return `viewport ${w}x${h} (the page ${g.iw}x${g.ih})`;
          if (settled || Date.now() > deadline) {
            if (was) p.setViewportSize(was).catch(() => {});
            throw new Error(`the page can't be ${w}x${h}: it became ${g.iw}x${g.ih}, so it is going back to ${was ? `${was.width}x${was.height}` : 'its size'}`);
          }
        }
      }
      const cdp = await p.context().newCDPSession(p);
      try {
        const { windowId, bounds: was } = await cdp.send('Browser.getWindowForTarget');
        // The page is the window less its frame (the tab strip and the toolbar, when headed).
        const before = await geometry(p);
        const [iw, ih] = [w - (before.ow - before.iw), h - (before.oh - before.ih)];
        // A window no larger than its frame would leave no page: refused before it is tried, as
        // there is no size to suggest and nothing to undo.
        if (iw < 1 || ih < 1) {
          throw new Error(
            `the window can't be ${w}x${h}: a window of ${w}x${h} leaves no page, as its frame alone is ` +
              `${before.ow - before.iw}x${before.oh - before.ih}. It is still ${before.ow}x${before.oh}.`,
          );
        }
        await cdp.send('Browser.setWindowBounds', { windowId, bounds: { width: w, height: h } });
        // The window may come out of another size than asked: Chromium's headed window is never
        // narrower than 500 px, and no page is over 9000 px. Said, and undone, rather than a page
        // of another size than asked for.
        const right = (g) => g.ow === w && g.oh === h && g.iw === iw && g.ih === ih;
        const deadline = Date.now() + 2000;
        let g = await geometry(p);
        while (!right(g) && Date.now() < deadline) {
          await new Promise((r) => setTimeout(r, 50));
          g = await geometry(p);
        }
        if (!right(g)) {
          await cdp.send('Browser.setWindowBounds', { windowId, bounds: { width: was.width, height: was.height } });
          const why = headed && w < 500 ? ' (a headed Chromium window is at least 500 px wide)' : '';
          throw new Error(
            `the window can't be ${w}x${h}: it became ${g.ow}x${g.oh}, the page ${g.iw}x${g.ih}${why}, so it is back at ` +
              `${was.width}x${was.height}. For a page of ${iw}x${ih}: \`browser stop\`, then ` +
              `\`browser start --headless --size ${iw}x${ih}\``,
          );
        }
        return `window ${w}x${h} (the page ${g.iw}x${g.ih})`;
      } finally {
        await cdp.detach().catch(() => {});
      }
    },
    async webauthn(a) {
      const p = page();
      if (a[0] === 'add') {
        let w = webauthn.get(p);
        if (w === undefined) {
          const cdp = await p.context().newCDPSession(p);
          await cdp.send('WebAuthn.enable');
          w = { cdp, ids: [] };
          webauthn.set(p, w);
        }
        const { authenticatorId } = await w.cdp.send('WebAuthn.addVirtualAuthenticator', {
          options: {
            protocol: 'ctap2',
            transport: 'internal',
            hasResidentKey: true,
            hasUserVerification: true,
            isUserVerified: true,
            automaticPresenceSimulation: true,
          },
        });
        w.ids.push(authenticatorId);
        return authenticatorId;
      }
      if (a[0] === 'credentials') {
        const w = webauthn.get(p);
        if (w === undefined) throw new Error('this page has no authenticator: `browser webauthn add` first');
        const out = [];
        for (const authenticatorId of w.ids) {
          const { credentials } = await w.cdp.send('WebAuthn.getCredentials', { authenticatorId });
          for (const c of credentials) {
            out.push({ rpId: c.rpId, isResidentCredential: c.isResidentCredential, signCount: c.signCount });
          }
        }
        return JSON.stringify(out, null, 2);
      }
      throw new UsageError('usage: browser webauthn add | credentials');
    },
    async 'screen-xy'(a) {
      const [x, y] = await toScreen(page(), num(a[0], 'X'), num(a[1], 'Y'));
      return `${x} ${y}`;
    },
    async 'term-cell'(a) {
      const { pos, opts: o } = parse('term-cell', a);
      const [col, row] = [num(pos[0], 'COL'), num(pos[1], 'ROW')];
      const p = page();
      // The app's test hook (web/tests/test-hook.ts, put in each page): the terminal shown.
      const cell = await p.evaluate(
        ([c, r]) => {
          let hook;
          try {
            hook = window.__salsaAppTest?.of();
          } catch {
            return null;
          }
          if (!hook || hook.kind() !== 'terminal') return null;
          const { cols, rows } = hook.terminalSize();
          return { ...hook.cellCenter(c, r), cols, rows };
        },
        [col, row],
      );
      if (cell === null) throw new Error('no Salsa terminal on this page');
      if (col >= cell.cols || row >= cell.rows) throw new Error(`the terminal is ${cell.cols}x${cell.rows}`);
      const [x, y] = o.screen ? await toScreen(p, cell.x, cell.y) : [Math.round(cell.x), Math.round(cell.y)];
      return `${x} ${y}`;
    },
  };

  let stopping = false;
  const server = http.createServer((req, res) => {
    let body = '';
    req.setEncoding('utf8');
    req.on('data', (chunk) => (body += chunk));
    req.on('end', async () => {
      let reply;
      try {
        const { cmd, argv: args, cwd: from, stdin } = JSON.parse(body);
        if (cmd === 'stop') {
          // The state goes first, so that a `browser start` meanwhile starts a browser of its own,
          // whose state this one's end then leaves alone. The client waits for this process to end.
          stopping = true;
          fs.rmSync(STATE, { force: true });
          res.end(JSON.stringify({ ok: true, result: 'Stopped the browser.', pid: process.pid }));
          await browser.close().catch(() => {});
          push?.child.kill('SIGTERM');
          removeShortTmp();
          process.exit(0);
        }
        if (cmd === 'status') {
          reply = {
            ok: true,
            result:
              `running ${opts.firefox ? 'Firefox' : 'Chromium'} (${headed ? `headed on DISPLAY=:${desk.display}` : 'headless'}), ${pages.filter((p) => !p.isClosed()).length} page(s)` +
              (push ? `\npush service: ${push.url} (list it in [notify] push_services; its log: ${push.log}, its messages: ${push.url}/messages)` : ''),
          };
        } else if (!Object.hasOwn(commands, cmd)) {
          reply = { ok: false, error: unknown(cmd) };
        } else {
          const out = await commands[cmd](args, from || process.cwd(), stdin);
          reply = out instanceof Outcome ? { ok: true, result: out.result, code: out.code } : { ok: true, result: out };
        }
      } catch (e) {
        reply = { ok: false, error: String(e?.message ?? e).split('\n').slice(0, 12).join('\n'), code: e instanceof UsageError ? 2 : 1 };
      }
      res.end(JSON.stringify(reply));
    });
  });
  server.listen(0, '127.0.0.1', () => {
    const state = { pid: process.pid, port: server.address().port, headed, size: `${width}x${height}${opts.phone ? ', a phone' : ''}`, browser: opts.firefox ? 'firefox' : 'chromium' };
    if (headed) state.display = desk.display;
    if (push) state.push = push.url;
    fs.writeFileSync(STATE, JSON.stringify(state) + '\n');
  });
  browser.on('disconnected', () => {
    if (stopping) return; // `browser stop`: its state is gone already, and may be another's by now
    fs.rmSync(STATE, { force: true });
    push?.child.kill('SIGTERM');
    removeShortTmp();
    process.exit(1);
  });
}

// --- main ----------------------------------------------------------------------------------------

const [cmd, ...rest] = process.argv.slice(2);
if (!cmd || cmd === '--help' || cmd === '-h' || cmd === 'help') {
  console.log(USAGE);
} else if (cmd === 'serve') {
  await serve(rest);
} else if (wantsHelp(rest)) {
  // Here, never in the daemon: a command's --help is its lines of the usage, and nothing else.
  if (!COMMANDS.includes(cmd)) fail(unknown(cmd));
  console.log(usageOf(cmd));
} else {
  // A command typed wrong fails here, with no browser touched.
  try {
    if (Object.hasOwn(FLAGS, cmd)) parse(cmd, rest);
  } catch (e) {
    if (e instanceof UsageError) fail(e.message, 2);
    throw e;
  }
  if (cmd === 'start') await start(rest);
  else if (cmd === 'stop' && readState() === null) console.log('No browser is running.');
  else await request(cmd, rest);
}
