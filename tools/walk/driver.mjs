// driver: a WebDriver server over the harness's browsers (Playwright's Chromium and Firefox, from
// web/node_modules), so that `walk` drives them on this machine as it drives a real browser's own
// driver elsewhere: the same steps, the same page scripts. `local` (beside this file) starts it.
//
//   node driver.mjs --browser chromium|firefox [--port N] [--parent PID] [--display :N]
//
// --display: the browser is headed on that X display (an Xvfb of the caller's: never the
// machine's own). Firefox there is in the page's desktop mode, as a person's is: WebGL2 by Mesa's
// llvmpipe and H.264 by the dev shell's libavcodec (tools/harness/firefox-media.mjs), where
// headless it has no GL at all. That is how `local` gives Firefox an RDP desktop.
//
// prints one JSON line once it listens ({url, browser, version, pid}), and stops on SIGTERM, or
// when PID is gone. It serves what the walk's client calls and no more: one session at a time,
// one page, scripts (run past the page's CSP, as a real driver's are, and looking into nothing the
// script doesn't), an element's click, clear and keys, key and pointer actions, a screenshot and
// the window's size. Anything else is `unknown command`, said loudly: a step that needs more gets
// it added here, with a test in driver_test.py.
//
// Where it differs from a real driver: the browser is headless (headed with --display) and accepts the dev server's
// self-signed certificate (a session's `acceptInsecureCerts` is ignored); a click waits up to 1 s
// for its element to be shown, still and unobscured, then answers `element click intercepted`
// (the walk tries again until its own deadline); the window's size is the viewport's.

import http from 'node:http';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { firefoxDesktopMode } from '../harness/firefox-media.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '../..');
const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
// W3C WebDriver's keys (§17.4.2) by Playwright's names.
const KEYS = {
  '\ue003': 'Backspace', '\ue004': 'Tab', '\ue006': 'Enter', '\ue007': 'Enter', '\ue008': 'Shift',
  '\ue009': 'Control', '\ue00a': 'Alt', '\ue00c': 'Escape', '\ue00d': ' ', '\ue00e': 'PageUp',
  '\ue00f': 'PageDown', '\ue010': 'End', '\ue011': 'Home', '\ue012': 'ArrowLeft', '\ue013': 'ArrowUp',
  '\ue014': 'ArrowRight', '\ue015': 'ArrowDown', '\ue016': 'Insert', '\ue017': 'Delete', '\ue03d': 'Meta',
};
const BUTTONS = ['left', 'middle', 'right'];

class DriverError extends Error {
  constructor(error, message, status = 500) {
    super(message);
    this.error = error;
    this.status = status;
  }
}

function options(argv) {
  const opts = {};
  for (let i = 0; i < argv.length; i += 2) {
    if (!argv[i].startsWith('--') || argv[i + 1] === undefined) throw new Error(`driver: ${argv[i]}: --NAME VALUE`);
    opts[argv[i].slice(2)] = argv[i + 1];
  }
  if (opts.browser !== 'chromium' && opts.browser !== 'firefox') throw new Error('driver: --browser chromium|firefox');
  return opts;
}

function playwright() {
  const require = createRequire(path.join(ROOT, 'web', 'package.json'));
  try {
    return require('playwright-core');
  } catch {
    throw new Error('driver: Playwright is missing: run `just web-install` (npm ci in web/) first');
  }
}

/** A Playwright error as WebDriver names it. */
function translate(e) {
  if (e instanceof DriverError) return e;
  const text = String(e?.message ?? e);
  if (e?.name === 'TimeoutError') return new DriverError('element click intercepted', text, 400);
  if (/Target page, context or browser has been closed/.test(text)) return new DriverError('no such window', text, 404);
  return new DriverError('javascript error', text);
}

class Session {
  constructor(id, context, page, headed = false) {
    this.id = id;
    this.headed = headed;
    this.context = context;
    this.page = page;
    this.elements = new Map();
    this.next = 0;
    this.script = 60_000;
    this.pageLoad = 60_000;
  }

  element(id) {
    const handle = this.elements.get(id);
    if (!handle) throw new DriverError('no such element', `no element ${id} in this session`, 404);
    return handle;
  }

  /** An element's command: an element of a page that has gone since is stale, as a real driver's. */
  async on(id, command) {
    try {
      return await command(this.element(id));
    } catch (e) {
      if (/Execution context was destroyed|Cannot find context|not attached to the DOM/.test(String(e?.message))) {
        throw new DriverError('stale element reference', `element ${id} is of a page that has gone: ${e.message}`, 404);
      }
      throw e;
    }
  }

  /** A script's argument: an element's reference becomes its handle, inside lists and objects too. */
  argument(value) {
    if (Array.isArray(value)) return value.map((v) => this.argument(v));
    if (value && typeof value === 'object') {
      if (typeof value[ELEMENT] === 'string') return this.element(value[ELEMENT]);
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, this.argument(v)]));
    }
    return value;
  }

  /** A script's result: an element becomes a reference; anything else is its JSON. */
  async result(handle) {
    const element = handle.asElement();
    if (element) {
      const id = `e${++this.next}`;
      this.elements.set(id, element);
      return { [ELEMENT]: id };
    }
    try {
      return (await handle.jsonValue()) ?? null;
    } finally {
      await handle.dispose().catch(() => {});
    }
  }

  async execute({ script, args }) {
    // The body is compiled here and called through the browser's own protocol, which the page's
    // CSP doesn't govern (it forbids eval in the page): as a real driver's Execute Script.
    const body = new Function('__args', `return (function () {${script}\n}).apply(null, __args);`);
    let timer;
    const late = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new DriverError('script timeout', `the script didn't end within ${this.script} ms`)), this.script);
    });
    try {
      return await this.result(await Promise.race([this.page.evaluateHandle(body, this.argument(args ?? [])), late]));
    } finally {
      clearTimeout(timer);
    }
  }

  async click(id) {
    const el = this.element(id);
    // An <option> is chosen through its <select>, as WebDriver's Element Click says.
    const select = (await el.evaluateHandle((e) => (e instanceof HTMLOptionElement ? e.closest('select') : null))).asElement();
    if (select) await select.selectOption(el, { timeout: 1000 });
    else await el.click({ timeout: 1000 });
  }

  async sendKeys(id, text) {
    if (typeof text !== 'string') throw new DriverError('invalid argument', 'text: a string', 400);
    await this.element(id).focus();
    await this.type([...text]);
  }

  async type(keys) {
    for (const key of keys) {
      await this.key('down', key);
      await this.key('up', key);
    }
  }

  async key(way, value) {
    const name = KEYS[value] ?? value;
    try {
      await this.page.keyboard[way](name);
    } catch (e) {
      // A character Playwright's US layout has no key for goes in as text, once, on its way down.
      if (!/Unknown key/.test(String(e?.message))) throw e;
      if (way === 'down') await this.page.keyboard.insertText(value);
    }
  }

  async actions({ actions }) {
    for (const source of actions ?? []) {
      for (const a of source.actions ?? []) {
        if (a.type === 'pause') await new Promise((r) => setTimeout(r, a.duration ?? 0));
        else if (source.type === 'key' && a.type === 'keyDown') await this.key('down', a.value);
        else if (source.type === 'key' && a.type === 'keyUp') await this.key('up', a.value);
        else if (source.type === 'pointer' && a.type === 'pointerMove' && (a.origin ?? 'viewport') === 'viewport') {
          await this.page.mouse.move(a.x, a.y, { steps: a.duration ? 5 : 1 });
        } else if (source.type === 'pointer' && a.type === 'pointerDown') await this.page.mouse.down({ button: BUTTONS[a.button ?? 0] });
        else if (source.type === 'pointer' && a.type === 'pointerUp') await this.page.mouse.up({ button: BUTTONS[a.button ?? 0] });
        else throw new DriverError('unsupported operation', `driver.mjs has no ${source.type} action ${a.type}${a.origin ? ` from ${JSON.stringify(a.origin)}` : ''}`);
      }
    }
  }

  async rect(body) {
    if (body && Number.isInteger(body.width) && Number.isInteger(body.height)) {
      const want = { width: body.width, height: body.height };
      const was = this.page.viewportSize();
      if (!this.headed) {
        await this.page.setViewportSize(want);
      } else if (was?.width !== want.width || was?.height !== want.height) {
        // Headed Firefox on an Xvfb with no window manager sizes the page, but Juggler's wait for
        // it never ends (as the harness's `browser resize` found): the page's own size says when.
        this.page.setViewportSize(want).catch(() => {});
        const end = Date.now() + 5000;
        for (;;) {
          const got = await this.page.evaluate(() => [innerWidth, innerHeight]);
          if (got[0] === want.width && got[1] === want.height) break;
          if (Date.now() > end) throw new DriverError('unable to set window rect', `the page became ${got[0]}x${got[1]}, not ${want.width}x${want.height}`);
          await new Promise((r) => setTimeout(r, 50));
        }
      }
    }
    return { x: 0, y: 0, ...this.page.viewportSize() };
  }
}

/** The page's console, its workers' and its uncaught errors, timed, on stderr (`local` keeps it as
 * driver-BROWSER.log with a failed walk's server logs): what the page did when a step failed. */
function recordConsole(page) {
  const line = (where, type, text) =>
    process.stderr.write(`${new Date().toISOString()} console ${where} ${type}: ${text.slice(0, 2000)}\n`);
  // A worker's messages are its own listener's (Playwright may tell the page of them too).
  page.on('console', (m) => m.worker?.() || line('page', m.type(), m.text()));
  page.on('pageerror', (e) => line('page', 'uncaught', String(e?.stack ?? e)));
  page.on('worker', (w) => {
    const where = `worker ${w.url().split('/').pop()}`;
    w.on('console', (m) => line(where, m.type(), m.text()));
  });
}

async function main() {
  const opts = options(process.argv.slice(2));
  const firefox = opts.browser === 'firefox';
  const env = { ...process.env };
  // Never a window on the machine's own display: on --display's alone, or none.
  delete env.WAYLAND_DISPLAY;
  delete env.DISPLAY;
  const headless = !opts.display;
  if (!headless) env.DISPLAY = opts.display;
  // Headed, in the page's desktop mode as a person's Firefox is: WebGL2 by llvmpipe, and H.264 by
  // the dev shell's libavcodec (tools/harness/firefox-media.mjs).
  const media = firefox && !headless ? firefoxDesktopMode(env) : null;
  const browser = firefox
    ? await playwright().firefox.launch({
        headless,
        env: media?.env ?? env,
        ...(media ? { firefoxUserPrefs: media.prefs } : {}),
      })
    : await playwright().chromium.launch({
        headless,
        env,
        ...(process.env.SALSA_CHROMIUM ? { executablePath: process.env.SALSA_CHROMIUM } : {}),
      });
  let session = null;
  let count = 0;

  async function newSession() {
    if (session) throw new DriverError('session not created', `Session is already started (${session.id}): this driver has one`);
    const context = await browser.newContext({
      ignoreHTTPSErrors: true,
      viewport: { width: 1280, height: 900 },
      // A person's Chromium lets a page they act in write the clipboard; Firefox's contexts grant nothing by name.
      permissions: firefox ? [] : ['clipboard-write'],
    });
    const page = await context.newPage();
    recordConsole(page);
    session = new Session(`${opts.browser}-${process.pid}-${++count}`, context, page, !headless);
    return {
      sessionId: session.id,
      capabilities: {
        browserName: opts.browser, browserVersion: browser.version(), platformName: process.platform,
        acceptInsecureCerts: true, 'salsa:driver': `tools/walk/driver.mjs: Playwright's, ${headless ? 'headless' : `headed on ${opts.display}`}`,
      },
    };
  }

  async function route(method, url, body) {
    if (method === 'GET' && url === '/status') return { ready: session === null, message: `driver.mjs: ${opts.browser} ${browser.version()}` };
    if (method === 'POST' && url === '/session') return newSession();
    const m = /^\/session\/([^/]+)(\/.*)?$/.exec(url);
    if (!m) throw new DriverError('unknown command', `${method} ${url}`, 404);
    if (!session || m[1] !== session.id) throw new DriverError('invalid session id', `no session ${m[1]}`, 404);
    const s = session;
    const rest = m[2] ?? '';
    const op = `${method} ${rest.replace(/^\/element\/[^/]+/, '/element/ID')}`;
    const id = /^\/element\/([^/]+)/.exec(rest)?.[1];
    switch (op) {
      case 'DELETE ':
        session = null;
        await s.context.close();
        return null;
      case 'POST /timeouts':
        if (Number.isFinite(body.script)) s.script = body.script;
        if (Number.isFinite(body.pageLoad)) s.pageLoad = body.pageLoad;
        return null;
      case 'POST /url':
        await s.page.goto(body.url, { waitUntil: 'load', timeout: s.pageLoad });
        return null;
      case 'GET /url':
        return s.page.url();
      case 'POST /execute/sync':
        return s.execute(body);
      case 'POST /element/ID/click':
        await s.on(id, () => s.click(id));
        return null;
      case 'POST /element/ID/clear':
        await s.on(id, (el) => el.fill('', { timeout: 1000 }));
        return null;
      case 'POST /element/ID/value':
        await s.on(id, () => s.sendKeys(id, body.text));
        return null;
      case 'POST /actions':
        await s.actions(body);
        return null;
      case 'DELETE /actions':
        for (const key of ['Shift', 'Control', 'Alt', 'Meta']) await s.page.keyboard.up(key);
        return null;
      case 'GET /screenshot':
        return (await s.page.screenshot()).toString('base64');
      case 'POST /window/rect':
        return s.rect(body);
      case 'GET /window/rect':
        return s.rect(null);
      default:
        throw new DriverError('unknown command', `driver.mjs doesn't serve ${method} ${rest}: add it there, and to driver_test.py`, 404);
    }
  }

  // One command at a time, in the order they came: a browser has one keyboard and one mouse.
  let turn = Promise.resolve();
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      turn = turn.then(async () => {
        let status = 200;
        let value;
        try {
          const text = Buffer.concat(chunks).toString('utf8');
          value = await route(req.method, req.url.replace(/\/$/, '') || '/', text ? JSON.parse(text) : {});
        } catch (raw) {
          const e = translate(raw);
          status = e.status;
          value = { error: e.error, message: e.message, stacktrace: '' };
        }
        // --debug 1: a line per command, and what a failed one said (Playwright's own words).
        if (opts.debug) process.stderr.write(`${req.method} ${req.url} ${status}${status === 200 ? '' : ` ${value.error}: ${value.message}`}\n`);
        res.writeHead(status, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-cache' });
        res.end(JSON.stringify({ value: value ?? null }));
      });
    });
  });
  let stopping = false;
  const stop = async () => {
    stopping = true;
    server.close();
    await browser.close().catch(() => {});
    process.exit(0);
  };
  process.on('SIGTERM', stop);
  process.on('SIGINT', stop);
  process.on('SIGHUP', stop);
  browser.on('disconnected', () => stopping || process.exit(1));
  if (opts.parent) {
    setInterval(() => {
      try {
        process.kill(Number(opts.parent), 0);
      } catch {
        stop();
      }
    }, 500).unref();
  }
  server.listen(Number(opts.port ?? 0), '127.0.0.1', () => {
    const url = `http://127.0.0.1:${server.address().port}`;
    process.stdout.write(JSON.stringify({ url, browser: opts.browser, version: browser.version(), pid: process.pid }) + '\n');
  });
}

main().catch((e) => {
  process.stderr.write(`${e?.message ?? e}\n`);
  process.exit(1);
});
