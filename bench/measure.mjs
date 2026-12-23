// `bench/run measure`: the benchmark's measures, in one headless browser behind the link. It
// does the same work in each product, one product at a time, and writes every sample it takes
// to the file bench/run named, as it goes. report.py turns the samples into rows.
//
//   node measure.mjs CONFIG.json     (bench/run writes CONFIG and reads what this writes)
//
// What only the bench's own side can do (change the link, start a scene on a desktop, read the
// servers' CPU and memory, dump a desktop's framebuffer) it asks bench/run for: a JSON line on
// stdout, the answer a line on stdin. So stdout is that channel's alone; progress goes to stderr.

import fs from 'node:fs';
import readline from 'node:readline';
import { codeAge, compare, firstPicture, keyLatency, motionStats, pictureStats, psnr, readCode, realPicture, sharpAt } from './frames.mjs';
import {
  PRODUCTS, capabilities, close, decode, decodePng, key, launch, linkCounters, newContext, oneToOne, open, quiet, regionOf,
  Screencast, failure, settle, settleOnPicture, shot, signIn, sleep,
} from './rig.mjs';

const cfg = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const plan = cfg.plan;
const log = (msg) => process.stderr.write(`measure: ${msg}\n`);
const out = { started: new Date().toISOString(), sessions: [], samples: [], outcomes: { resilience: [], failures: [] }, notes: [], scene_delay_ms: {} };
const save = () => fs.writeFileSync(cfg.out, JSON.stringify(out));

// --- bench/run, on the other end of stdout and stdin -----------------------------------------------

const waiting = new Map();
let seq = 0;
readline.createInterface({ input: process.stdin }).on('line', (line) => {
  const m = JSON.parse(line);
  const done = waiting.get(m.id);
  waiting.delete(m.id);
  done?.(m);
});
function control(cmd, args = {}) {
  const id = ++seq;
  return new Promise((resolve, reject) => {
    waiting.set(id, (m) => (m.error ? reject(new Error(`${cmd}: ${m.error}`)) : resolve(m.result)));
    process.stdout.write(JSON.stringify({ id, cmd, ...args }) + '\n');
  });
}

// --- Samples -----------------------------------------------------------------------------------------

/** Every sample taken, in order: a step whose session failed under it takes its own back. */
const journal = [];
function sample(id, protocol, profile, product, value) {
  let s = out.samples.find((x) => x.id === id && x.protocol === protocol && x.profile === profile && x.product === product);
  if (!s) out.samples.push((s = { id, protocol, profile, product, values: [] }));
  s.values.push(value === null || value === undefined || Number.isNaN(value) ? null : +(+value).toFixed(3));
  journal.push([s, s.values.length - 1]);
}

const DESKTOP = { vnc: 'vnc', rdp: 'rdp' };
/** The parts of the run left out (`--skip`): first, input, workloads, motion, clarity, cold, outages. */
const skip = new Set(plan.skip ?? []);
const TIMEOUT = 90000;
let turn = 0;
/** The products measured (`--products`: both by default), in an order that alternates each time
 * it is asked for. */
const measured = plan.products ?? ['salsa', 'guacamole'];
const order = () => (turn++ % 2 === 0 ? ['salsa', 'guacamole'] : ['guacamole', 'salsa']).filter((p) => measured.includes(p));

async function note(session, profile, purpose) {
  const info = await session.page.evaluate(PRODUCTS[session.product].info).catch(() => ({}));
  out.sessions.push({ profile, protocol: session.protocol, product: session.product, purpose, transport: info.transport ?? null, egress: info.egress ?? null, session: info.session ?? null });
}

// --- First picture -----------------------------------------------------------------------------------

const urls = { salsa: {}, guacamole: {} };

async function opened(context, product, protocol, extra = {}) {
  const s = await open(context, cfg, product, protocol, { timeout: TIMEOUT, quietMs: protocol === 'rdp' ? 2000 : 1000, pause: 300, ...extra });
  urls[product][protocol] = s.url;
  return s;
}

/** Warm opens: each a page of its own from the product's home. On the run's first profile one
 * open comes first that isn't counted: it fills the browser's cache, which the later profiles
 * then have. */
async function firstPictures(context, profile, protocol) {
  // One open all the same when the first pictures are skipped: it finds each session's address.
  const first = profile === plan.profiles[0] ? 0 : 1;
  for (let i = first; i <= (skip.has('first') ? first : plan.opens); i++) {
    for (const product of order()) {
      await control('link', { profile });
      const s = await opened(context, product, protocol);
      if (i > 0) {
        const last = s.cast.last();
        const real = last !== null && realPicture(pictureStats(decode(last), s.region), protocol) && (await failure(s)) === null;
        const ok = s.connected && s.settled && real;
        if (!ok) out.outcomes.failures.push({ profile, protocol, product, during: 'an open', why: (await failure(s)) ?? (s.connected ? 'no picture of the session' : 'never connected'), session: null });
        sample('first_picture.warm', protocol, profile, product, ok ? s.first_picture_ms : null);
      }
      await note(s, profile, i > 0 ? 'open' : 'warm-up');
      await close(s);
      await sleep(200);
    }
  }
  save();
}

/** Cold opens: a browser profile with nothing cached, signed in, straight to the session's
 * address. The time is from the navigation; the weight is what crossed the link by then. */
async function coldOpens(browser, state, profile, protocol) {
  for (let i = 0; i < plan.cold_opens; i++) {
    for (const product of order()) {
      const url = urls[product][protocol];
      if (!url) continue;
      await control('link', { profile });
      const context = await newContext(browser, cfg, { viewport: cfg.pages[product], storageState: state });
      try {
        const page = await context.newPage();
        const cdp = await context.newCDPSession(page);
        const finished = [];
        page.on('requestfinished', (request) => finished.push({ request, t: Date.now() }));
        const cast = new Screencast(cdp);
        await cast.start();
        const counters = [linkCounters(cfg)];
        const timer = setInterval(() => counters.push(linkCounters(cfg)), 100);
        const t0 = Date.now();
        await page.goto(url, { timeout: TIMEOUT, waitUntil: 'commit' });
        const p = PRODUCTS[product];
        const ok = await page.waitForFunction(p.ready, null, { timeout: TIMEOUT, polling: 50 }).then(() => true, () => false);
        await sleep(300);
        const region = await regionOf(page, p.region, cfg.viewport);
        const settled = await settleOnPicture(cast, region, protocol, { quietMs: protocol === 'rdp' ? 2000 : 1000, deadlineMs: 45000 });
        clearInterval(timer);
        // A first picture is of a session: a page that settled on anything else has none.
        const last = cast.last();
        const real = last !== null && realPicture(pictureStats(decode(last), region), protocol) && (await page.evaluate(p.failed)) === null;
        const first = ok && settled && real ? firstPicture(cast.since(t0), t0, region, decode) : null;
        if (process.env.SALSA_BENCH_DEBUG) await page.screenshot({ path: `${cfg.out_dir}/cold-${profile}-${protocol}-${product}-${i}.png` });
        if (first === null) out.outcomes.failures.push({ profile, protocol, product, during: 'a cold open', why: (await page.evaluate(p.failed).catch(() => null)) ?? (ok ? 'no picture of the session' : 'never connected'), session: null });
        sample('first_picture.cold', protocol, profile, product, first);
        if (first !== null) {
          const at = t0 + first;
          const before = counters.filter((c) => c.t <= at).pop() ?? counters[0];
          sample('cold.transfer_kb', protocol, profile, product, (before.down - counters[0].down + before.up - counters[0].up) / 1000);
          const mine = finished.filter((f) => f.t <= at);
          sample('cold.requests', protocol, profile, product, mine.length);
          // The web client's code: what was sent of it, and what it is unpacked.
          let sent = 0;
          let unpacked = 0;
          for (const { request } of mine) {
            const response = await request.response().catch(() => null);
            const type = (response?.headers()['content-type'] ?? '').split(';')[0];
            if (!/javascript|wasm|css/.test(type)) continue;
            const sizes = await request.sizes().catch(() => null);
            sent += (sizes?.responseBodySize ?? 0) + (sizes?.responseHeadersSize ?? 0);
            unpacked += (await response.body().catch(() => Buffer.alloc(0))).length;
          }
          sample('client.code_transfer_kb', protocol, profile, product, sent / 1000);
          sample('client.code_uncompressed_kb', protocol, profile, product, unpacked / 1000);
        }
        await cast.stop();
      } finally {
        await context.close();
      }
    }
  }
  save();
}

// --- Work ------------------------------------------------------------------------------------------

/** Empties the line typed into. A chord's letter is lowercase, as a keyboard sends it with no
 * Shift: `Control+U` would reach a VNC server as Ctrl+Shift+U. */
const clearLine = (s) => s.page.keyboard.press('Control+u');

async function focus(s) {
  const r = s.region;
  // The middle of the terminal the scenes put on a desktop, and of an SSH session's own.
  await s.page.mouse.click(r.x + 560, r.y + 380);
  await sleep(300);
}

/** What the work is done in: an SSH session's own shell, or the terminal a scene puts on the
 * desktop. */
async function surface(s, mode) {
  // The scene a session's last piece of work left is the one this needs: nothing to set up.
  if (s.surface === mode && mode === 'type') return;
  s.surface = mode;
  if (DESKTOP[s.protocol]) {
    await control('scene', { desktop: DESKTOP[s.protocol], mode });
    await settle(s.cast, s.region, { quietMs: 800, deadlineMs: 15000 });
  }
  await focus(s);
  if (s.protocol === 'ssh' && mode === 'scroll') {
    await s.page.keyboard.type(`for i in $(seq 1 100000); do echo "${cfg.scroll_line}"; sleep 0.02; done`);
    await s.page.keyboard.press('Enter');
  }
  await sleep(500);
}

async function endSurface(s, mode) {
  if (s.protocol === 'ssh' && mode === 'scroll') {
    await s.page.keyboard.press('Control+c');
    await sleep(300);
    await s.page.keyboard.press('Control+l');
  }
  s.surface = null;
  await sleep(300);
}

/** Keys into the surface, one at a time: each from its DevTools event to the first frame that
 * shows half of what it changed. */
async function latencies(s, profile) {
  for (let k = 0; k < plan.keys; k++) {
    if (k > 0 && k % 30 === 0) {
      await clearLine(s);
      await sleep(600);
    }
    s.cast.trim();
    await sleep(120 + Math.random() * 120);
    const t0 = Date.now();
    await key(s.cdp, 'x');
    await quiet(s.cast, t0);
    sample('input.latency', s.protocol, profile, s.product, keyLatency(s.cast.since(t0), t0, s.region, decode));
  }
  await clearLine(s);
  await sleep(300);
}

const idle = async () => {};

function typing(s) {
  return async (signal) => {
    let n = 0;
    while (!signal.aborted) {
      await key(s.cdp, 'abcdefghijklmnopqrstuvwxyz'[n % 26]);
      if (++n % 50 === 0) await clearLine(s);
      await sleep(100);
    }
    await clearLine(s);
  };
}

/** The terminal's title bar, dragged 120 px right and 60 down, then back, over and over. */
function dragging(s) {
  return async (signal) => {
    const m = s.page.mouse;
    let x = s.region.x + cfg.terminal.x + 300;
    let y = s.region.y + cfg.terminal.y + 12;
    let dir = 1;
    while (!signal.aborted) {
      await m.move(x, y);
      await m.down();
      for (let i = 1; i <= 30; i++) {
        await m.move(x + dir * i * 4, y + dir * i * 2);
        await sleep(33);
      }
      await m.up();
      x += dir * 120;
      y += dir * 60;
      dir = -dir;
    }
  };
}

/** A timed piece of work in a session: the link's bytes both ways, the product's servers' CPU
 * and the browser's, and the page's JS heap at its end. */
async function work(s, profile, name, seconds, fn, record = true) {
  const stop = new AbortController();
  await s.cdp.send('Performance.enable').catch(() => {});
  const p0 = await control('proc');
  const b0 = linkCounters(cfg);
  const running = fn(stop.signal);
  await sleep(seconds * 1000);
  const b1 = linkCounters(cfg);
  const p1 = await control('proc');
  stop.abort();
  await running;
  if (!record) return;
  const secs = (b1.t - b0.t) / 1000;
  sample(`bandwidth.${name}.down`, s.protocol, profile, s.product, ((b1.down - b0.down) * 8) / secs / 1000);
  sample(`bandwidth.${name}.up`, s.protocol, profile, s.product, ((b1.up - b0.up) * 8) / secs / 1000);
  const span = p1.t - p0.t;
  sample(`server.cpu.${name}`, s.protocol, profile, s.product, ((p1.products[s.product].cpu_s - p0.products[s.product].cpu_s) / span) * 100);
  if (name === 'typing' || name === 'video') {
    sample(`browser.cpu.${name}`, s.protocol, profile, s.product, ((p1.browser.cpu_s - p0.browser.cpu_s) / span) * 100);
    const metrics = await s.cdp.send('Performance.getMetrics').catch(() => ({ metrics: [] }));
    const heap = metrics.metrics.find((m) => m.name === 'JSHeapUsedSize')?.value;
    sample(`browser.heap_mb.${name}`, s.protocol, profile, s.product, heap === undefined ? null : heap / 1e6);
  }
}

/** The scene's time code in a frame of the session's page (of any scale), or null. */
function codeOf(s, frame) {
  const img = decode(frame);
  return readCode(img, s.region.x + cfg.motion.x, s.region.y + cfg.motion.y, img.width / cfg.pages[s.product].width);
}

/** Waits until the motion scene shows in the page, in a frame that came after `since` and, with
 * `madeAfter`, was made on the target after it. The frame's time, or null at the deadline. */
async function live(s, since, deadlineMs, madeAfter = false) {
  const end = Date.now() + deadlineMs;
  for (;;) {
    const last = s.cast.last();
    if (last && last.t >= since) {
      const code = codeOf(s, last);
      if (code !== null) {
        const age = codeAge(last.t, code);
        if (madeAfter ? last.t - age >= since : age < 20000) return last.t;
      }
    }
    if (Date.now() > end) return null;
    if (s.cast.frames.length > 50) s.cast.trim();
    await sleep(60);
  }
}

/** Smaller frames while the motion scene is read: its blocks are big, and a second of full
 * frames is 60 JPEGs to decode. */
async function castScaled(s, scale) {
  await s.cast.stop();
  await s.cast.start({ scale, page: cfg.pages[s.product] });
  await sleep(300);
}

/** The motion scene in a window, watched for `seconds`: the frames shown, the longest freeze,
 * their age; and, where the profile's bandwidth is measured, the work's bytes and CPU. */
async function video(s, profile, bandwidth) {
  const desktop = DESKTOP[s.protocol];
  s.surface = null;
  await control('scene', { desktop, mode: 'video' });
  // How old a frame already is when the target's own screen shows it: once a desktop.
  out.scene_delay_ms[desktop] ??= (await control('scene_delay', { desktop })).median_ms;
  await castScaled(s, 0.5);
  await s.page.mouse.move(s.region.x + 100, s.region.y + 700);
  const up = await live(s, Date.now(), 20000);
  if (up === null) {
    out.notes.push(`${s.product} ${s.protocol} on ${profile}: the motion scene never showed`);
    for (const id of ['smooth.fps', 'smooth.freeze_ms', 'smooth.lag_ms']) sample(id, s.protocol, profile, s.product, null);
  } else {
    await sleep(1500);
    s.cast.trim();
    const t0 = Date.now();
    await work(s, profile, 'video', bandwidth ? plan.seconds.video : plan.motion_seconds, idle, bandwidth);
    const t1 = Date.now();
    const stats = motionStats(s.cast.since(t0).map((f) => ({ t: f.t, code: codeOf(s, f) })), t0, t1);
    sample('smooth.fps', s.protocol, profile, s.product, stats.fps);
    sample('smooth.freeze_ms', s.protocol, profile, s.product, stats.freeze_ms);
    sample('smooth.lag_ms', s.protocol, profile, s.product, stats.lag_ms);
  }
  if (s.cast.scale !== 1) await castScaled(s, 1);
}

/** The target's own framebuffer, now, as a picture ({width, height, channels: 3, data}). */
async function target(desktop) {
  const r = await control('xshot', { desktop });
  const data = fs.readFileSync(r.path);
  fs.unlinkSync(r.path);
  return { width: r.width, height: r.height, channels: 3, data };
}

const slowLink = (profile) => Boolean(cfg.profiles[profile].down_kbit && cfg.profiles[profile].down_kbit <= 2000);

/** The `text` scene on the session's desktop, settled, the pointer off the text. */
async function textScene(s, profile) {
  if (s.surface === 'text') return;
  s.surface = 'text';
  await control('scene', { desktop: DESKTOP[s.protocol], mode: 'text' });
  await s.page.mouse.move(s.region.x + s.region.width - 3, s.region.y + s.region.height - 3);
  await settle(s.cast, s.region, { quietMs: 1500, deadlineMs: slowLink(profile) ? 40000 : 15000 });
  await sleep(slowLink(profile) ? 3000 : 1000);
}

/** A text-heavy screen: how close the page's settled picture is to the target's own, taken at
 * the same moment. */
async function settledPicture(s, profile) {
  await textScene(s, profile);
  const [want, got] = await Promise.all([target(DESKTOP[s.protocol]), shot(s)]);
  const c = compare(decodePng(got.png), want);
  if (process.env.SALSA_BENCH_DEBUG) fs.writeFileSync(`${cfg.out_dir}/clarity-${profile}-${s.protocol}-${s.product}.png`, got.png);
  sample('clarity.psnr_db', s.protocol, profile, s.product, c.psnr_db);
  sample('clarity.ssim', s.protocol, profile, s.product, c.ssim);
  sample('clarity.exact_pct', s.protocol, profile, s.product, c.exact_pct);
}

/** Motion over the text, then none: the text is uncovered and stays. How long the page's
 * picture takes from then to be as sharp as it gets. */
async function timeToSharp(s, profile, i) {
  const desktop = DESKTOP[s.protocol];
  await textScene(s, profile);
  await control('scene', { desktop, mode: 'video-over' });
  await sleep(3000);
  const stopped = await control('scene', { desktop, mode: 'video-stop' });
  const shots = [];
  const end = Date.now() + (slowLink(profile) ? 15000 : 4000);
  while (Date.now() < end) {
    shots.push(await shot(s));
    await sleep(150);
  }
  await sleep(500);
  const [want, last] = await Promise.all([target(desktop), shot(s)]);
  shots.push(last);
  const series = shots.map((x) => ({ t: x.t, psnr: psnr(decodePng(x.png), want) }));
  sample('clarity.sharp_ms', s.protocol, profile, s.product, sharpAt(series, stopped.t));
}

/** One product's session of one protocol on one profile, and the work done in it, a step at a
 * time. A step the session didn't live through has no numbers (what it sampled is struck out),
 * the failure is recorded with the product's own word for it, and the next step gets a new
 * session. */
async function block(context, profile, protocol, product, repeat) {
  const bandwidth = plan.bandwidth_profiles.includes(profile);
  await control('link', { profile });
  let s = null;
  const step = async (name, fn) => {
    const mark = journal.length;
    const began = Date.now();
    let why = null;
    try {
      if (s === null) {
        s = await opened(context, product, protocol);
        await oneToOne(s, cfg);
      }
      await fn();
      why = await failure(s);
    } catch (e) {
      why = `${(s && (await failure(s))) ?? 'the rig'}: ${String(e.message).split('\n')[0]}`;
    }
    if (process.env.SALSA_BENCH_DEBUG) log(`  ${product} ${protocol} ${name}: ${((Date.now() - began) / 1000).toFixed(1)} s`);
    if (why === null) return;
    for (const [samples, i] of journal.slice(mark)) samples.values[i] = null;
    const session = s ? await s.page.evaluate(PRODUCTS[product].info).then((i) => i.session, () => null) : null;
    out.outcomes.failures.push({ profile, protocol, product, during: name, why, session });
    log(`${product} ${protocol} on ${profile}: the session failed during ${name}: ${why}`);
    if (s) {
      if (process.env.SALSA_BENCH_DEBUG) await s.page.screenshot({ path: `${cfg.out_dir}/failed-${profile}-${protocol}-${product}-${name}.png` }).catch(() => {});
      await close(s).catch(() => {});
    }
    s = null;
  };
  try {
    if (repeat === 0 && !skip.has('input')) {
      await step('input', async () => {
        await surface(s, 'type');
        await latencies(s, profile);
      });
    }
    if (repeat === 0 && profile === plan.memory_profile) {
      await step('memory', async () => {
        await sleep(1000);
        const p = await control('proc');
        sample('server.mem_session_mb', protocol, profile, product, p.products[product].pss_mb);
      });
    }
    if (bandwidth && !skip.has('workloads')) {
      await step('idle', async () => {
        await surface(s, 'type');
        await work(s, profile, 'idle', plan.seconds.idle, idle);
      });
      await step('typing', async () => {
        await surface(s, 'type');
        await work(s, profile, 'typing', plan.seconds.typing, typing(s));
      });
      await step('scroll', async () => {
        await surface(s, 'scroll');
        await work(s, profile, 'scroll', plan.seconds.scroll, idle);
        await endSurface(s, 'scroll');
      });
      if (DESKTOP[protocol]) {
        await step('drag', async () => {
          await surface(s, 'type');
          await work(s, profile, 'drag', plan.seconds.drag, dragging(s));
        });
      }
    }
    if (DESKTOP[protocol]) {
      const clear = repeat === 0 && plan.clarity_profiles.includes(profile) && !skip.has('clarity');
      if (clear) await step('settled picture', () => settledPicture(s, profile));
      if ((repeat === 0 || bandwidth) && !skip.has('motion')) {
        await step('video', () => video(s, profile, bandwidth));
        // The motion scene's end, a step of its own: a session it ends had its video measured.
        await step('the end of the video', async () => {
          await control('scene', { desktop: DESKTOP[protocol], mode: 'type' });
          await settle(s.cast, s.region, { quietMs: 800, deadlineMs: 10000 });
        });
      }
      if (clear) for (let i = 0; i < plan.clarity_repeats; i++) await step('time to sharp', () => timeToSharp(s, profile, i));
    }
    if (s) await note(s, profile, 'work');
  } finally {
    if (s) await close(s).catch(() => {});
    if (DESKTOP[protocol]) await control('scene', { desktop: DESKTOP[protocol], mode: 'type' }).catch(() => {});
    save();
  }
}

// --- Outages -----------------------------------------------------------------------------------------

/** Whether the page shows that it lost its session: Guacamole's status dialog. */
const dialog = () => {
  const m = document.querySelector('.client-status-modal, guac-modal .notification');
  return m !== null && m.offsetParent !== null;
};

async function reconnectButton(s) {
  const button = s.page.getByRole('button', { name: /reconnect/i }).first();
  if (await button.isVisible().catch(() => false)) {
    await button.click().catch(() => {});
    return true;
  }
  return false;
}

async function outages(context, profile) {
  for (const protocol of plan.resilience_protocols.filter((p) => cfg.plan.protocols.includes(p))) {
    for (const product of order()) {
      await control('link', { profile });
      const s = await opened(context, product, protocol);
      try {
        await oneToOne(s, cfg);
        if (protocol === 'ssh') {
          await focus(s);
          await control('file', { name: 'pid.before', remove: true });
          await s.page.keyboard.type('echo $$ > pid.before');
          await s.page.keyboard.press('Enter');
        } else {
          await control('scene', { desktop: DESKTOP[protocol], mode: 'video' });
          await castScaled(s, 0.5);
          await live(s, Date.now(), 20000);
        }
        await sleep(1500);
        for (const seconds of plan.drops) {
          const info0 = await s.page.evaluate(PRODUCTS[product].info);
          const before = protocol === 'ssh' ? (await control('file', { name: 'pid.before' })).text.trim() : null;
          if (protocol === 'ssh') await control('file', { name: 'pid.after', remove: true });
          let lost = false;
          let acted = false;
          const watch = setInterval(() => s.page.evaluate(dialog).then((d) => (lost ||= d), () => {}), 250);
          await control('drop', { on: true });
          await sleep(seconds * 1000);
          const restored = (await control('drop', { on: false, profile })).t;
          let back = null;
          let same = null;
          for (const wait of [60000, 45000]) {
            if (protocol === 'ssh') {
              const end = Date.now() + wait;
              while (back === null && Date.now() < end) {
                await s.page.keyboard.type('echo $$ >> pid.after').catch(() => {});
                await s.page.keyboard.press('Enter').catch(() => {});
                await sleep(400);
                const text = (await control('file', { name: 'pid.after' })).text.trim();
                if (text) {
                  back = Date.now();
                  same = text.split('\n')[0] === before;
                }
              }
            } else {
              back = await live(s, restored, wait, true);
            }
            if (back !== null || acted) break;
            // Nothing came back by itself: what a person would do.
            acted = true;
            if (!(await reconnectButton(s))) await s.page.reload().catch(() => {});
          }
          clearInterval(watch);
          const info1 = await s.page.evaluate(PRODUCTS[product].info).catch(() => ({}));
          if (protocol !== 'ssh') same = product === 'salsa' ? info0.session !== null && info0.session === info1.session : !lost;
          const ms = back === null ? null : Math.max(0, back - restored);
          sample(`resilience.recover_${seconds}s`, protocol, profile, product, ms);
          out.outcomes.resilience.push({ protocol, profile, product, drop_s: seconds, recover_ms: ms, same_session: same, acted, dialog: lost });
          log(`outage ${seconds} s, ${product} ${protocol}: ${ms === null ? 'not back' : `${Math.round(ms)} ms`}${same ? ', the same session' : ', another session'}${acted ? ', after a person acted' : ''}`);
          await sleep(3000);
        }
        if (protocol !== 'ssh') await control('scene', { desktop: DESKTOP[protocol], mode: 'type' });
        await note(s, profile, 'outage');
      } finally {
        await close(s).catch(() => {});
        save();
      }
    }
  }
}

// --- The run -----------------------------------------------------------------------------------------

let browser;
let failed = null;
try {
  const launched = await launch(cfg);
  browser = launched.browser;
  const { context } = launched;
  out.browser = { name: 'chromium', version: browser.version(), channel: cfg.browser?.channel ?? null, executable: cfg.browser?.executable ?? null, headless: true };
  out.capabilities = await capabilities(context, cfg);
  await signIn(context, cfg, TIMEOUT);
  out.pages = cfg.pages;
  const state = await context.storageState();
  for (const profile of plan.profiles) {
    await control('phase', { name: `${profile}: first picture` });
    for (const protocol of plan.protocols) await firstPictures(context, profile, protocol);
    await control('phase', { name: `${profile}: input, workloads, motion${plan.clarity_profiles.includes(profile) ? ', clarity' : ''}` });
    for (const protocol of plan.protocols) {
      for (const product of order()) await block(context, profile, protocol, product, 0);
      if (plan.bandwidth_profiles.includes(profile)) {
        for (let r = 1; r < plan.bandwidth_repeats; r++) for (const product of order()) await block(context, profile, protocol, product, r);
      }
    }
    if (plan.cold_profiles.includes(profile) && !skip.has('cold')) {
      await control('phase', { name: `${profile}: cold opens` });
      for (const protocol of plan.protocols) await coldOpens(browser, state, profile, protocol);
    }
    if (profile === plan.resilience_profile && !skip.has('outages')) {
      await control('phase', { name: `${profile}: outages` });
      await outages(context, profile);
    }
  }
  await control('phase', { name: 'done' });
} catch (e) {
  failed = String(e?.stack ?? e);
  log(`failed: ${failed}`);
  out.error = failed;
} finally {
  out.finished = new Date().toISOString();
  save();
  await control('link', { profile: 'lan' }).catch(() => {});
  if (browser) await browser.close().catch(() => {});
}
process.exit(failed ? 1 : 0);
