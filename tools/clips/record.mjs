#!/usr/bin/env node
// Records one clip of the real app: `just clips NAME` (README.md beside this file).
//
//   node tools/clips/record.mjs NAME
//
// It starts the stage (tools/clips/stage: a Salsa of its own, with a shell and a desktop), opens
// the app in a headless Chromium, runs scenes/NAME.mjs, which drives the page as a person would,
// and writes target/clips/NAME.webm (the full clip), NAME.webp (the animation a README shows)
// and review/NAME-sheet.png (nine of its pictures, to look at). The pictures are the page's own,
// from DevTools' screencast, each shown for as long as the page showed it.

import { execFile, spawn } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { promisify } from 'node:util';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.join(HERE, '..', '..');
const require = createRequire(path.join(REPO, 'web', 'package.json'));
const { chromium } = require('playwright-core');
const run = promisify(execFile);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (msg) => process.stderr.write(`clips: ${msg}\n`);

/** The animation: this wide, under this size; tried in order (frames a second, libwebp's quality). */
const INLINE_WIDTH = 880;
const INLINE_BYTES = 3_000_000;
const INLINE_TRIES = [[20, 82], [15, 75], [15, 60], [12, 50], [12, 40], [10, 35], [10, 25], [8, 20]];
/** The full clip: at most this wide, at this many frames a second. */
const VIDEO_WIDTH = 1920;
const FPS = 30;
/** The page is drawn at this many device pixels a CSS pixel, so that the full clip is sharp. */
const SCALE = 2;
/** What a clip's length should be (seconds): outside it, the run says so. */
const LENGTH = [8, 25];

const name = process.argv[2];
if (!name || !/^[a-z0-9][a-z0-9-]*$/.test(name)) {
  log('usage: node tools/clips/record.mjs NAME (scenes/NAME.mjs: lower case, digits and dashes)');
  process.exit(2);
}
const scene = await import(pathToFileURL(path.join(HERE, 'scenes', `${name}.mjs`)));
const slot = process.env.SALSA_SLOT ? `-slot${process.env.SALSA_SLOT}` : '';
const OUT = path.join(REPO, 'target', 'clips');
const WORK = path.join(REPO, 'target', `clips-work${slot}`, name);
const STAGE_DIR = path.join(REPO, 'target', `clips-stage${slot}`);

/** The stage: the one already running in this slot (left there on purpose, to try a scene again
 * and again), or one of this run's own, stopped at the end. */
async function startStage(opts = {}) {
  const file = path.join(STAGE_DIR, 'stage.json');
  if (fs.existsSync(file)) {
    const running = JSON.parse(fs.readFileSync(file, 'utf8'));
    const listening = await new Promise((resolve) => {
      const socket = net.connect(Number(new URL(running.url).port), '127.0.0.1');
      socket.once('connect', () => resolve(true)).once('error', () => resolve(false));
    });
    if (listening) {
      log(`using the stage that is running at ${running.url} (its state is as the last scene left it)`);
      return { ...running, stop: async () => {} };
    }
  }
  const args = ['--dir', STAGE_DIR];
  if (opts.size) args.push('--size', opts.size);
  if (opts.page) args.push('--page', path.resolve(HERE, 'desk', opts.page));
  for (const t of opts.prod ?? []) args.push('--prod', t);
  if (opts.toml) {
    const file = path.join(WORK, 'stage.toml');
    fs.writeFileSync(file, opts.toml);
    args.push('--toml', file);
  }
  const child = spawn(path.join(HERE, 'stage'), args, { stdio: ['ignore', 'pipe', 'inherit'] });
  const stop = async () => {
    if (child.exitCode !== null) return;
    child.kill('SIGTERM');
    await new Promise((r) => child.once('exit', r));
  };
  const line = await new Promise((resolve, reject) => {
    let out = '';
    child.stdout.on('data', (d) => {
      out += d;
      if (out.includes('\n')) resolve(out.split('\n')[0]);
    });
    child.once('exit', (code) => reject(new Error(`the stage exited (${code}) before it was ready`)));
  });
  return { ...JSON.parse(line), stop };
}

/** In every page, before its scripts: a pointer drawn where the mouse is (a screencast has none),
 * and a ring where it presses. It is a popover, so that it is above the page's own dialogs. */
function pointerHook() {
  if (window.top !== window) return;
  let el = null;
  let shown = 0;
  const make = () => {
    if (el?.isConnected) return el;
    el = document.createElement('div');
    el.setAttribute('popover', 'manual');
    el.setAttribute('aria-hidden', 'true');
    el.style.cssText = 'position:fixed;inset:0 auto auto 0;margin:0;padding:0;border:0;background:none;overflow:visible;width:0;height:0;pointer-events:none;';
    // Built piece by piece: the app's content security policy refuses markup's inline styles.
    const ring = document.createElement('div');
    ring.style.cssText = 'position:absolute;left:-18px;top:-18px;width:36px;height:36px;border-radius:50%;background:rgba(232,89,12,.35);transform:scale(0);opacity:0';
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('width', '22');
    svg.setAttribute('height', '30');
    svg.setAttribute('viewBox', '0 0 22 30');
    svg.style.cssText = 'position:absolute;left:-2px;top:-2px;filter:drop-shadow(0 1px 2px rgba(0,0,0,.45))';
    const arrow = document.createElementNS(ns, 'path');
    arrow.setAttribute('d', 'M2 2 L2 23 L7.5 18 L11.5 27.5 L15 26 L11 16.8 L18.5 16.8 Z');
    arrow.setAttribute('fill', '#111');
    arrow.setAttribute('stroke', '#fff');
    arrow.setAttribute('stroke-width', '1.6');
    arrow.setAttribute('stroke-linejoin', 'round');
    svg.appendChild(arrow);
    el.append(ring, svg);
    document.documentElement.appendChild(el);
    return el;
  };
  const place = (x, y) => {
    if (!document.documentElement) return;
    const p = make();
    p.style.transform = `translate(${x}px, ${y}px)`;
    const now = performance.now();
    if (!p.matches(':popover-open') || now - shown > 150) {
      if (p.matches(':popover-open')) p.hidePopover();
      p.showPopover();
      shown = now;
    }
    sessionStorage.setItem('__clip_pointer', `${x},${y}`);
  };
  const restore = () => {
    const at = sessionStorage.getItem('__clip_pointer');
    if (at) place(...at.split(',').map(Number));
  };
  window.addEventListener('mousemove', (e) => place(e.clientX, e.clientY), true);
  window.addEventListener('mousedown', (e) => {
    place(e.clientX, e.clientY);
    make().firstChild.animate([{ transform: 'scale(.3)', opacity: 1 }, { transform: 'scale(1)', opacity: 0 }], { duration: 450, easing: 'ease-out' });
  }, true);
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', restore);
  else restore();
}

/** What a scene gets: the page, and a person's hands on it. Times are the wall clock's (ms). */
class Clip {
  constructor(page, cdp, stage, frames) {
    Object.assign(this, { page, cdp, stage, url: stage.url, targets: stage.targets });
    this.frames = frames;
    this.at = { x: 640, y: 360 };
    this.from = null;
    this.to = null;
    /** Parts of the recording played faster, or left out: [from, to, factor]. */
    this.edits = [];
    this.cleanups = [];
    this.notes = [];
  }

  /** The recording starts here: what came before was setting up. */
  async start() {
    await sleep(150);
    this.from = Date.now();
  }

  /** The recording ends here (else when the scene returns). */
  async stop() {
    this.to ??= Date.now();
  }

  pause(ms) {
    return sleep(ms);
  }

  /** Runs `fn`, and plays that part `factor` times faster: a wait nobody wants to watch. The
   * clip's caption must then say that waits are shortened. */
  async fast(factor, fn) {
    const t = Date.now();
    try {
      return await fn();
    } finally {
      this.edits.push([t, Date.now(), factor]);
    }
  }

  /** Runs `fn`, and leaves that part out: the picture jumps from before it to after it. */
  cut(fn) {
    return this.fast(Infinity, fn);
  }

  /** Where a target is on the page: a point {x, y}, a selector or a locator (its middle, once it
   * is visible; `dx`, `dy` move off the middle). */
  async point(target, { dx = 0, dy = 0, timeout = 30000 } = {}) {
    if (typeof target === 'object' && 'x' in target) return target;
    const loc = typeof target === 'string' ? this.page.locator(target).first() : target;
    await loc.waitFor({ state: 'visible', timeout });
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    return { x: b.x + b.width / 2 + dx, y: b.y + b.height / 2 + dy };
  }

  /** Moves the pointer there as a hand does: eased, on a slight arc, longer for a longer way. */
  async move(target, opts = {}) {
    const to = await this.point(target, opts);
    const from = this.at;
    const dist = Math.hypot(to.x - from.x, to.y - from.y);
    const ms = opts.ms ?? Math.min(900, Math.max(260, 180 + dist * 0.9));
    const steps = Math.max(2, Math.round(ms / 16));
    const bend = dist * 0.06;
    const nx = dist ? -(to.y - from.y) / dist : 0;
    const ny = dist ? (to.x - from.x) / dist : 0;
    const t0 = Date.now();
    for (let i = 1; i <= steps; i++) {
      const p = i / steps;
      const e = p < 0.5 ? 4 * p * p * p : 1 - (-2 * p + 2) ** 3 / 2;
      const arc = Math.sin(Math.PI * e) * bend;
      await this.page.mouse.move(from.x + (to.x - from.x) * e + nx * arc, from.y + (to.y - from.y) * e + ny * arc);
      await sleep(Math.max(0, t0 + (ms * i) / steps - Date.now()));
    }
    this.at = to;
  }

  /** Moves there, rests a moment, and clicks. */
  async click(target, opts = {}) {
    await this.move(target, opts);
    await sleep(opts.rest ?? 180);
    await this.page.mouse.down();
    await sleep(70);
    await this.page.mouse.up();
    await sleep(opts.after ?? 250);
  }

  /** Types into whatever has the focus, a key at a time, at a person's uneven pace. */
  async type(text, { delay = 75 } = {}) {
    for (const ch of text) {
      await this.page.keyboard.type(ch);
      await sleep(delay * (0.6 + Math.random() * 0.9) + (ch === ' ' ? delay * 0.5 : 0));
    }
  }

  async press(key, { after = 200 } = {}) {
    await this.page.keyboard.press(key);
    await sleep(after);
  }

  /** A program on this machine, with the desktop's DISPLAY (xdotool, to arrange its windows). */
  async sh(cmd, args = [], { input } = {}) {
    const p = run(cmd, args, { cwd: REPO, env: { ...process.env, DISPLAY: this.stage.display } });
    if (input !== undefined) p.child.stdin.end(input);
    return (await p).stdout;
  }

  /** `salsa ARGS` on the stage's state directory (`salsa policy set FILE`, …). */
  salsa(args, opts) {
    return this.sh(this.stage.bin, [...args, '--state-dir', this.stage.state_dir], opts);
  }

  /** One call of Salsa's API as the page's person (an admin): `api('GET', '/runs')`. */
  api(method, route, body, headers = {}) {
    return this.page.evaluate(async ([method, route, body, headers]) => {
      const r = await fetch(`/api/v1${route}`, { method, headers: { 'content-type': 'application/json', ...headers }, body: body === undefined ? undefined : JSON.stringify(body) });
      const text = await r.text();
      if (!r.ok) throw new Error(`${method} ${route}: ${r.status} ${text}`);
      return text ? JSON.parse(text) : null;
    }, [method, route, body, headers]);
  }

  /** An LLM provider that answers with the steps given, in order, for one run started from the
   * app (tools/harness/agent-run --no-run: the harness's README lists the steps). A scripted
   * model drives the real agent loop on the real target; a caption must not call it a model's
   * own work. `pace` is the seconds each answer takes. Returns the provider's name. */
  async scripted(steps, { provider = 'scripted', pace } = {}) {
    const args = ['--no-run', '--url', this.url, '--provider', provider, ...(pace ? ['--pace', String(pace)] : []), '--', ...steps];
    const out = await this.sh(path.join(REPO, 'tools', 'harness', 'agent-run'), args);
    this.cleanups.push(() => this.sh(path.join(REPO, 'tools', 'harness', 'agent-run'), ['--stop', out.trim(), '--rm']));
    this.notes.push('a scripted model (tools/harness/agent-run) answered the agent loop');
    return JSON.parse(out).provider;
  }

  /** An Anthropic provider from this run's environment, as `just demo-local` reads it
   * (ANTHROPIC_API_KEY, and ANTHROPIC_BASE_URL, ANTHROPIC_MODEL, ANTHROPIC_CA_FILE beside it).
   * Returns its name, or null when there is no key. Never open its settings in a clip. */
  async anthropic({ provider = 'claude', model } = {}) {
    const key = process.env.ANTHROPIC_API_KEY;
    if (!key) return null;
    const args = ['provider', 'set', provider, '--replace', '--kind', 'anthropic', '--model', model ?? process.env.ANTHROPIC_MODEL ?? 'claude-sonnet-5-5'];
    this.notes.push(`a real model answered the agent loop (${args.at(-1)})`);
    if (process.env.ANTHROPIC_BASE_URL) args.push('--base-url', process.env.ANTHROPIC_BASE_URL);
    if (process.env.ANTHROPIC_CA_FILE) args.push('--ca-file', process.env.ANTHROPIC_CA_FILE);
    // A failure is said in the CLI's own words alone: the command has the provider's address.
    await this.salsa(args, { input: `${key}\n` }).catch((e) => {
      throw new Error(`salsa provider set ${provider}: ${String(e.stderr ?? e.message).trim().split('\n').pop()}`);
    });
    return provider;
  }
}

/** The recording's time for a wall-clock time, with the edits applied (ms from the start). */
function played(t, from, edits) {
  let out = t - from;
  for (const [a, b, factor] of edits) {
    const part = Math.max(0, Math.min(t, b) - Math.max(from, a));
    out -= part * (1 - 1 / factor);
  }
  return out;
}

async function encode(frames, clip) {
  const { from, to, edits } = clip;
  // What was on the page at the start, then each picture until the end.
  let first = frames.findLastIndex((f) => f.t <= from);
  if (first < 0) first = 0;
  const shown = frames.slice(first).filter((f) => f.t <= to).map((f) => ({ file: f.file, at: Math.max(0, played(f.t, from, edits)) }));
  const total = played(to, from, edits);
  const lines = [];
  for (let i = 0; i < shown.length; i++) {
    const d = ((shown[i + 1]?.at ?? total) - shown[i].at) / 1000;
    if (d <= 0) continue;
    lines.push(`file '${shown[i].file}'`, `duration ${d.toFixed(4)}`);
  }
  // The concat demuxer gives the last file its duration only when it is named again.
  lines.push(`file '${shown[shown.length - 1].file}'`);
  const list = path.join(WORK, 'frames.txt');
  fs.writeFileSync(list, `${lines.join('\n')}\n`);
  fs.mkdirSync(path.join(OUT, 'review'), { recursive: true });
  const video = path.join(OUT, `${name}.webm`);
  const inline = path.join(OUT, `${name}.webp`);
  const sheet = path.join(OUT, 'review', `${name}-sheet.png`);
  const quiet = ['-hide_banner', '-loglevel', 'error', '-y'];
  const seconds = total / 1000;
  await run('ffmpeg', [...quiet, '-f', 'concat', '-safe', '0', '-i', list, '-t', seconds.toFixed(3),
    '-vf', `fps=${FPS},scale='min(${VIDEO_WIDTH},iw)':-2:flags=lanczos`, '-c:v', 'libvpx-vp9', '-crf', '30', '-b:v', '0',
    '-row-mt', '1', '-cpu-used', '3', '-pix_fmt', 'yuv420p', '-an', video]);
  let tried = null;
  for (const [fps, quality] of INLINE_TRIES) {
    await run('ffmpeg', [...quiet, '-i', video, '-vf', `fps=${fps},scale=${INLINE_WIDTH}:-2:flags=lanczos`, '-c:v', 'libwebp_anim',
      '-lossless', '0', '-q:v', String(quality), '-compression_level', '4', '-loop', '0', '-an', inline]);
    tried = { fps, quality, bytes: fs.statSync(inline).size };
    if (tried.bytes <= INLINE_BYTES) break;
  }
  await run('ffmpeg', [...quiet, '-i', video, '-vf', `fps=${(9 / seconds).toFixed(4)},scale=640:-2:flags=lanczos,tile=3x3`, '-frames:v', '1', '-update', '1', sheet]);
  return { seconds, video, inline, sheet, tried };
}

fs.rmSync(WORK, { recursive: true, force: true });
fs.mkdirSync(WORK, { recursive: true });
let stage = null;
let browser = null;
let clip = null;
let status = 0;
const stopAll = async () => {
  for (const c of clip?.cleanups ?? []) await c().catch((e) => log(`cleaning up: ${e.message.split('\n')[0]}`));
  await browser?.close().catch(() => {});
  await stage?.stop();
};
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => stopAll().then(() => process.exit(130)));
try {
  stage = await startStage(scene.stage);
  const viewport = scene.viewport ?? { width: 1120, height: 630 };
  const env = { ...process.env };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  browser = await chromium.launch({ headless: true, env, args: [`--window-size=${viewport.width},${viewport.height}`, `--force-device-scale-factor=${SCALE}`] });
  const context = await browser.newContext({
    viewport, deviceScaleFactor: SCALE, ignoreHTTPSErrors: true, colorScheme: scene.theme ?? 'light',
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  await context.addInitScript(pointerHook);
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  const frames = [];
  cdp.on('Page.screencastFrame', (f) => {
    const file = path.join(WORK, `${String(frames.length).padStart(6, '0')}.jpg`);
    fs.writeFileSync(file, Buffer.from(f.data, 'base64'));
    frames.push({ t: f.metadata.timestamp * 1000, file });
    cdp.send('Page.screencastFrameAck', { sessionId: f.sessionId }).catch(() => {});
  });
  await page.goto(`${stage.url}/app`);
  await cdp.send('Page.startScreencast', { format: 'jpeg', quality: 92, everyNthFrame: 1, maxWidth: viewport.width * SCALE, maxHeight: viewport.height * SCALE });
  clip = new Clip(page, cdp, stage, frames);
  clip.at = { x: viewport.width / 2, y: viewport.height / 2 };
  await scene.default(clip);
  await clip.stop();
  await sleep(200);
  await cdp.send('Page.stopScreencast').catch(() => {});
  if (clip.from === null) throw new Error('the scene never called clip.start()');
  if (frames.length === 0) throw new Error('the page drew nothing');
  const made = await encode(frames, clip);
  const mb = (file) => `${(fs.statSync(file).size / 1e6).toFixed(2)} MB`;
  log(`${name}: ${made.seconds.toFixed(1)} s`);
  log(`  ${path.relative(REPO, made.video)} (${mb(made.video)})`);
  log(`  ${path.relative(REPO, made.inline)} (${mb(made.inline)}, ${made.tried.fps} frames a second, quality ${made.tried.quality})`);
  log(`  ${path.relative(REPO, made.sheet)} (look at it, and at the clip, before you call it done)`);
  for (const n of [...new Set(clip.notes)]) log(`  note: ${n}`);
  if (clip.edits.length) log('  note: parts of it are played faster or left out (say so in its caption)');
  if (made.seconds < LENGTH[0] || made.seconds > LENGTH[1]) log(`  warning: a clip should be ${LENGTH[0]} to ${LENGTH[1]} s long`);
  if (made.tried.bytes > INLINE_BYTES) log(`  warning: the animation is over ${INLINE_BYTES / 1e6} MB at the lowest quality: shorten the clip`);
} catch (e) {
  log(`${name} failed: ${e?.stack ?? e}`);
  if (clip?.page) await clip.page.screenshot({ path: path.join(WORK, 'failed.png') }).then(() => log(`the page then: ${path.join(WORK, 'failed.png')}`), () => {});
  status = 1;
}
await stopAll();
process.exit(status);
