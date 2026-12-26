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
import { control } from './control.mjs';
import { changed, codeAge, compare, firstPicture, keyLatency, motionStats, pictureStats, psnr, readCode, realPicture, sameRun, samples, sharpAt } from './frames.mjs';
import {
  PRODUCTS, capabilities, close, decode, decodePng, key, launch, linkCounters, newContext, oneToOne, open, quiet, regionOf,
  Screencast, failure, settle, settleOnPicture, shot, signIn, sleep,
} from './rig.mjs';

const cfg = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const plan = cfg.plan;
const log = (msg) => process.stderr.write(`measure: ${msg}\n`);
const out = { started: new Date().toISOString(), sessions: [], samples: [], outcomes: { resilience: [], failures: [], sharp: [], drags: [] }, notes: [], scene_delays: [] };
const save = () => fs.writeFileSync(cfg.out, JSON.stringify(out));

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
/** The products measured, in an order that alternates each time it is asked for. */
const order = () => (turn++ % 2 === 0 ? ['salsa', 'guacamole'] : ['guacamole', 'salsa']).filter((p) => plan.products.includes(p));
/** The parts of the run done in a session kept open (`block`). */
const blockRuns = ['input', 'workloads', 'motion', 'clarity'].some((part) => !skip.has(part));

/** What Salsa's app remembers of WebTransport here: the edges where it lost a race, which get
 * WSS alone for an hour (the app's `transport-memory.ts`). */
const MEMORY_KEY = 'salsa.transport.webtransport-lost';
const remembered = (page) => page.evaluate((key) => localStorage.getItem(key), MEMORY_KEY).catch(() => null);

/** A profile is another network: what the app learned of WebTransport on the last one (or
 * under an outage the rig made) isn't true of it, as a person's browser on that network would
 * never have learned it. Within a profile the memory is the product's own, and stays. */
async function forgetTransport(context) {
  const page = await context.newPage();
  try {
    await page.goto(cfg.urls.salsa + '/healthz', { timeout: TIMEOUT });
    await page.evaluate((key) => localStorage.removeItem(key), MEMORY_KEY);
  } finally {
    await page.close();
  }
}

/** Records a session: what carried it and why, and how its picture came. */
async function note(session, profile, purpose) {
  const info = await session.page.evaluate(PRODUCTS[session.product].info).catch(() => ({}));
  const row = { profile, protocol: session.protocol, product: session.product, purpose, transport: info.transport ?? null, egress: info.egress ?? null, session: info.session ?? null };
  if (session.product === 'salsa') {
    const after = await remembered(session.page);
    row.transport_why = row.transport === 'webtransport' ? 'won the race'
      : session.memory ? 'the app remembered a lost race: WSS alone'
        : after ? 'lost the race' : row.transport === 'wss' ? 'WebTransport not offered or failed' : null;
  }
  out.sessions.push(row);
}

// --- First picture -----------------------------------------------------------------------------------

const urls = { salsa: {}, guacamole: {} };

async function opened(context, product, protocol, extra = {}) {
  let memory = null;
  const s = await open(context, cfg, product, protocol, {
    timeout: TIMEOUT, quietMs: protocol === 'rdp' ? 1500 : 800, pause: 200, ...extra,
    beforeClick: async (page) => { if (product === 'salsa') memory = await remembered(page); },
  });
  s.memory = memory;
  urls[product][protocol] = s.url;
  return s;
}

/** A warm open's first picture, sampled: null, and a failure recorded, without a real picture. */
async function sampleFirst(s, profile) {
  const last = s.cast.last();
  const real = last !== null && realPicture(pictureStats(decode(last), s.region), s.protocol) && (await failure(s)) === null;
  const ok = s.connected && s.settled && real;
  if (!ok) out.outcomes.failures.push({ profile, protocol: s.protocol, product: s.product, during: 'an open', why: (await failure(s)) ?? (s.connected ? 'no picture of the session' : 'never connected'), session: null });
  sample('first_picture.warm', s.protocol, profile, s.product, ok ? s.first_picture_ms : null);
}

/** Warm opens: each a page of its own from the product's home. On the run's first profile one
 * open comes first that isn't counted: it fills the browser's cache, which the later profiles
 * then have. One of the counted opens is the one the session's work is then done in (`block`). */
async function firstPictures(context, profile, protocol) {
  const warm = profile === plan.profiles[0] ? 1 : 0;
  const counted = skip.has('first') ? 0 : plan.opens - (blockRuns ? 1 : 0);
  for (let i = -warm; i < counted; i++) {
    for (const product of order()) {
      // The link as new for this turn: both products' i-th open meets the same losses.
      await control('link', { profile, turn: i + 1 });
      const s = await opened(context, product, protocol);
      if (i >= 0) await sampleFirst(s, profile);
      await note(s, profile, i >= 0 ? 'open' : 'warm-up');
      await close(s);
      await sleep(150);
    }
  }
  save();
}

/** Cold opens: a browser profile with nothing cached, signed in, straight to the session's
 * address. The time is from the navigation; the weight is what crossed the link by then. */
async function coldOpens(browser, state, profile, protocol) {
  for (let i = 0; i < (plan.cold_opens[profile] ?? 1); i++) {
    for (const product of order()) {
      let url = urls[product][protocol];
      if (!url) {
        // Nothing was opened warm in this run: one open finds the session's address.
        const s = await opened(context, product, protocol);
        url = s.url;
        await close(s);
      }
      await control('link', { profile, turn: 20 + i });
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
        if (process.env.SALSA_BENCH_DEBUG) {
          await page.screenshot({ path: `${cfg.out_dir}/cold-${profile}-${protocol}-${product}-${i}.png` });
          log(`  cold ${product} ${protocol}: ${finished.length} requests, workers ${page.workers().length}: ` +
            finished.map((f) => f.request.url().split('/').pop().split('?')[0]).filter((n) => /wasm|worker/.test(n)).join(' '));
        }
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
  // On a slow link a desktop's key is the link's round trip in both products: fewer of them.
  const n = DESKTOP[s.protocol] && !plan.bandwidth_profiles.includes(profile) ? plan.keys_slow_desktop : plan.keys;
  for (let k = 0; k < n; k++) {
    if (k > 0 && k % 30 === 0) {
      await clearLine(s);
      await sleep(600);
    }
    s.cast.trim();
    await sleep(80 + Math.random() * 100);
    const t0 = Date.now();
    await key(s.cdp, 'x');
    await quiet(s.cast, t0, { quietMs: 280 });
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

/** The terminal's title bar, dragged 120 px right and 60 down, then back, over and over, in
 * one press: the button goes down once and comes up at the end. (Let go and pressed again at
 * each turn, as it was, the xrdp desktop's window manager took about every third press for
 * something else than a move, in both products alike: the window stayed where it was for a
 * stroke or three, and the rows were those of a pointer moving over a still screen.)
 * `moved` gets where the target's own screen has the window before the first stroke and as
 * each ends (asked without waiting, so the strokes keep their pace), for `dragged`. */
function dragging(s, moved) {
  return async (signal) => {
    const m = s.page.mouse;
    const where = () => moved.push(control('window', { desktop: DESKTOP[s.protocol] }).catch((e) => ({ error: String(e.message) })));
    let x = s.region.x + cfg.terminal.x + 300;
    let y = s.region.y + cfg.terminal.y + 12;
    let dir = 1;
    where();
    await m.move(x, y);
    await m.down();
    // A move every 33 ms by the clock, not 33 ms after the page took the last one: how long a
    // page takes a pointer event differs by product and by link (a stroke of 30 moves took
    // 1.0 to 1.25 s), and a product that took them slower was moved, and drew, fewer times.
    let next = Date.now();
    while (!signal.aborted) {
      for (let i = 1; i <= 30; i++) {
        await m.move(x + dir * i * 4, y + dir * i * 2);
        next += 33;
        const wait = next - Date.now();
        if (wait > 0) await sleep(wait);
      }
      where();
      x += dir * 120;
      y += dir * 60;
      dir = -dir;
    }
    await m.up();
  };
}

/** A drag is a drag only if the window moved: each stroke took it at least half its 120 px the
 * stroke's way by the stroke's end, on the target's own screen (the product's picture of it
 * lags, and so may the window on a slow link, but not by half a stroke on the profiles the
 * drag is measured on). A try whose window stayed where it was is no measure of a drag, and
 * fails, for either product. */
async function dragged(moved) {
  const at = await Promise.all(moved);
  const bad = at.find((p) => p.error);
  if (bad) throw new Error(`the drag: ${bad.error}`);
  if (at.length < 3) throw new Error(`the drag: ${at.length - 1} stroke(s) in its time`);
  for (let k = 1; k < at.length; k++) {
    const dir = k % 2 === 1 ? 1 : -1;
    const dx = (at[k].x - at[k - 1].x) * dir;
    if (dx < 60) {
      throw new Error(`the drag: stroke ${k} of ${at.length - 1} moved the window ${at[k].x - at[k - 1].x} px across, not ${dir * 120} (it is at ${at.map((p) => `${p.x},${p.y}`).join(' ')})`);
    }
  }
}

/** What had its CPU read from ticks, each noted once. */
const coarse = new Set();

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
  const p1 = await control('proc', { since: p0.id });
  stop.abort();
  await running;
  if (!record) return;
  const secs = (b1.t - b0.t) / 1000;
  sample(`bandwidth.${name}.down`, s.protocol, profile, s.product, ((b1.down - b0.down) * 8) / secs / 1000);
  sample(`bandwidth.${name}.up`, s.protocol, profile, s.product, ((b1.up - b0.up) * 8) / secs / 1000);
  const span = p1.t - p0.t;
  // Each tree's threads' run time between the two readings (bench/configs.py's `cpu_between`):
  // the same reading and the same sum for either product's servers and for the browser.
  const used = (what, cpu) => {
    if (!cpu.precise && !coarse.has(what)) {
      coarse.add(what);
      out.notes.push(`${what}: its threads' run time (schedstat) couldn't be read, so its CPU is from /proc's ticks, a hundredth of a second each`);
    }
    return (cpu.cpu_s / span) * 100;
  };
  sample(`server.cpu.${name}`, s.protocol, profile, s.product, used(`${s.product}'s servers`, p1.since.products[s.product]));
  if (name === 'typing' || name === 'video') {
    sample(`browser.cpu.${name}`, s.protocol, profile, s.product, used('the browser', p1.since.browser));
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

/** The motion scene in a window, watched for a few seconds, two seconds at a time: for each
 * two seconds the frames shown, the longest freeze and the frames' age, less what the target's
 * own screen took to show them (measured just before, and recorded); and, where the profile's
 * bandwidth is measured, the work's bytes and CPU. */
async function video(s, profile, bandwidth) {
  const desktop = DESKTOP[s.protocol];
  s.surface = null;
  await control('scene', { desktop, mode: 'video' });
  await castScaled(s, 0.5);
  await s.page.mouse.move(s.region.x + 100, s.region.y + 700);
  const up = await live(s, Date.now(), 20000);
  if (up === null) {
    out.notes.push(`${s.product} ${s.protocol} on ${profile}: the motion scene never showed`);
    for (const id of ['smooth.fps', 'smooth.freeze_ms', 'smooth.lag_ms']) sample(id, s.protocol, profile, s.product, null);
  } else {
    await sleep(1200);
    const delay = (await control('scene_delay', { desktop })).median_ms ?? 0;
    out.scene_delays.push({ profile, protocol: s.protocol, product: s.product, ms: delay });
    s.cast.trim();
    const t0 = Date.now();
    await work(s, profile, 'video', bandwidth ? plan.seconds.video : plan.motion_seconds, idle, bandwidth);
    const t1 = Date.now();
    const readings = s.cast.since(t0).map((f) => ({ t: f.t, code: codeOf(s, f) }));
    for (let a = t0; a + 2000 <= t1; a += 2000) {
      const stats = motionStats(readings, a, a + 2000);
      sample('smooth.fps', s.protocol, profile, s.product, stats.fps);
      sample('smooth.freeze_ms', s.protocol, profile, s.product, stats.freeze_ms);
      sample('smooth.lag_ms', s.protocol, profile, s.product, stats.lag_ms === null ? null : Math.max(0, stats.lag_ms - delay));
    }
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

/** What counts as sharp: this close to the target's own framebuffer. */
const SHARP_DB = 45;

/** The target's framebuffer is the reference once this many captures in a row are the same. */
const STABLE = 3;

/**
 * A screen of small type. Motion is shown over it, then removed: the text is uncovered and
 * stays. `clarity.sharp_ms` is the time from then until the page's picture is within SHARP_DB of
 * the target's own framebuffer and stays so; when it never is within the window, there is no
 * time, and the outcome says how close it came. The picture at the window's end against the
 * target's, taken at the same moment, is the settled picture's PSNR, SSIM and exact pixels.
 *
 * The reference is the target's framebuffer once it has stopped changing: the first capture
 * that the STABLE - 1 after it equal, byte for byte. The target's own screen goes on changing
 * after the window is gone (the desktop's panel keeps the window's button for half a second:
 * captured every 100 ms, the screen was 25.3 dB from its final picture until 500 ms after the
 * stop, and the final picture from 620 ms on), and a reference taken 250 ms after the stop was
 * that passing picture: a product was sharp only if it showed it before the target left it. The
 * page's pictures are kept from the stop on and judged against the reference once there is one;
 * the time is still counted from the stop.
 */
async function sharpness(s, profile) {
  const desktop = DESKTOP[s.protocol];
  await textScene(s, profile);
  await control('scene', { desktop, mode: 'video-over' });
  await sleep(3000);
  const stopped = await control('scene', { desktop, mode: 'video-stop' });
  const series = [];
  const wait = slowLink(profile) ? plan.sharp_wait.slow : plan.sharp_wait.fast;
  const end = Date.now() + wait * 1000;
  let good = 0;
  let want = null;
  let wantAt = null;
  let captures = [];
  let kept = [];
  const judge = (x) => {
    const db = psnr(decodePng(x.png), want);
    series.push({ t: x.t, psnr: db });
    good = db >= SHARP_DB ? good + 1 : 0;
  };
  while (Date.now() < end && good < 3) {
    const x = await shot(s);
    if (want) judge(x);
    else {
      kept.push(x);
      const now = await target(desktop);
      const at = Date.now();
      captures = sameRun(captures, now, at);
      if (captures.length >= STABLE) {
        want = captures[0].picture;
        wantAt = captures[0].at;
        for (const k of kept) judge(k);
        kept = [];
      }
    }
    await sleep(120);
  }
  if (!want) {
    // The target never stood still within the wait: its last picture is the reference.
    want = (captures.at(-1) ?? { picture: await target(desktop) }).picture;
    for (const k of kept) judge(k);
    out.notes.push(`${s.product} ${s.protocol} on ${profile}: the target's screen never stood still for ${STABLE} captures after the motion stopped`);
  }
  const [now, last] = await Promise.all([target(desktop), shot(s)]);
  const c = compare(decodePng(last.png), now);
  series.push({ t: last.t, psnr: c.psnr_db });
  if (process.env.SALSA_BENCH_DEBUG) fs.writeFileSync(`${cfg.out_dir}/clarity-${profile}-${s.protocol}-${s.product}.png`, last.png);
  let first = series.length;
  while (first > 0 && series[first - 1].psnr >= SHARP_DB) first--;
  const ms = first < series.length ? Math.max(0, series[first].t - stopped.t) : null;
  sample('clarity.sharp_ms', s.protocol, profile, s.product, ms);
  sample('clarity.psnr_db', s.protocol, profile, s.product, c.psnr_db);
  sample('clarity.ssim', s.protocol, profile, s.product, c.ssim);
  sample('clarity.exact_pct', s.protocol, profile, s.product, c.exact_pct);
  out.outcomes.sharp.push({ profile, protocol: s.protocol, product: s.product, sharp_ms: ms === null ? null : Math.round(ms), reached_db: +c.psnr_db.toFixed(1),
    best_db: +Math.max(...series.map((x) => x.psnr)).toFixed(1), window_s: wait, reference_ms: wantAt === null ? null : Math.round(wantAt - stopped.t) });
}

/** One product's session of one protocol on one profile, and the work done in it, a step at a
 * time. A step the session didn't live through has no numbers (what it sampled is struck out),
 * the failure is recorded with the product's own word for it, and the next step gets a new
 * session. */
async function block(context, profile, protocol, product, repeat) {
  const bandwidth = plan.bandwidth_profiles.includes(profile);
  await control('link', { profile, turn: 10 + repeat });
  let s = null;
  let firstOpen = true;
  const step = async (name, fn) => {
    const mark = journal.length;
    const began = Date.now();
    let why = null;
    try {
      if (s === null) {
        s = await opened(context, product, protocol);
        // The session's own open is one of the first pictures, the first time.
        if (firstOpen && repeat === 0 && !skip.has('first')) await sampleFirst(s, profile);
        firstOpen = false;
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
    if (repeat === 0 && profile === plan.memory_profile && !skip.has('input')) {
      await step('memory', async () => {
        await sleep(1000);
        const p = await control('proc');
        sample('server.mem_session_mb', protocol, profile, product, p.products[product].pss_mb);
      });
    }
    if (bandwidth && !skip.has('workloads')) {
      await step('idle', async () => {
        await surface(s, 'type');
        for (let r = 0; r < (plan.idle_repeats ?? 1); r++) await work(s, profile, 'idle', plan.seconds.idle, idle);
      });
      await step('typing', async () => {
        await surface(s, 'type');
        await work(s, profile, 'typing', plan.seconds.typing, typing(s));
      });
      if (plan.seconds.scroll) await step('scroll', async () => {
        await surface(s, 'scroll');
        await work(s, profile, 'scroll', plan.seconds.scroll, idle);
        await endSurface(s, 'scroll');
      });
      if (DESKTOP[protocol] && plan.seconds.drag) {
        await step('drag', async () => {
          await surface(s, 'type');
          const moved = [];
          const t0 = Date.now();
          await work(s, profile, 'drag', plan.seconds.drag, dragging(s, moved));
          const t1 = Date.now();
          // How many pictures of the moving window the page showed a second (a frame whose
          // session differs from the one before by more than a pointer does), beside the
          // drag's rows: its CPU and bytes are for that many.
          const frames = s.cast.since(t0).filter((f) => f.t <= t1);
          let pictures = 0;
          for (let i = 1; i < frames.length; i++) {
            const [a, b] = [decode(frames[i - 1]), decode(frames[i])];
            if (changed(a, b, samples(b, s.region)) >= 0.003) pictures++;
          }
          out.outcomes.drags.push({ profile, protocol, product, fps: +(pictures / ((t1 - t0) / 1000)).toFixed(1), strokes: moved.length - 1 });
          if (process.env.SALSA_BENCH_DEBUG) log(`  ${product} ${protocol} drag: the window at ${(await Promise.all(moved)).map((p) => (p.error ? p.error : `${p.x},${p.y}`)).join(' ')}`);
          await dragged(moved);
        });
      }
    }
    if (DESKTOP[protocol]) {
      const clear = repeat === 0 && plan.clarity_profiles.includes(profile) && !skip.has('clarity');
      if ((repeat === 0 || bandwidth) && !skip.has('motion')) {
        await step('video', () => video(s, profile, bandwidth));
        // The motion scene's end, a step of its own: a session it ends had its video measured.
        await step('the end of the video', async () => {
          await control('scene', { desktop: DESKTOP[protocol], mode: 'type' });
          await settle(s.cast, s.region, { quietMs: 800, deadlineMs: 10000 });
        });
      }
      if (clear) for (let i = 0; i < plan.clarity_repeats; i++) await step('time to sharp', () => sharpness(s, profile));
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
  for (const protocol of Object.keys(plan.drops).filter((p) => plan.protocols.includes(p))) {
    const drops = Object.entries(plan.drops[protocol]).flatMap(([seconds, n]) => Array(n).fill(Number(seconds)));
    for (const product of order()) {
      await control('link', { profile, turn: 30 });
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
        for (const seconds of drops) {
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
          await sleep(1500);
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
    await forgetTransport(context);
    await control('phase', { name: `${profile}: first picture` });
    for (const protocol of plan.protocols) await firstPictures(context, profile, protocol);
    if (blockRuns) {
      await control('phase', { name: `${profile}: input, workloads, motion${plan.clarity_profiles.includes(profile) ? ', clarity' : ''}` });
      for (const protocol of plan.protocols) {
        for (const product of order()) await block(context, profile, protocol, product, 0);
        if (plan.bandwidth_profiles.includes(profile) && !skip.has('workloads')) {
          for (let r = 1; r < (plan.bandwidth_repeats[profile] ?? 1); r++) for (const product of order()) await block(context, profile, protocol, product, r);
        }
      }
    }
    if (plan.cold_profiles.includes(profile) && !skip.has('cold')) {
      await control('phase', { name: `${profile}: cold opens` });
      for (const protocol of plan.protocols) await coldOpens(browser, state, profile, protocol);
    }
    if (profile === plan.resilience_profile && !skip.has('outages')) {
      await control('phase', { name: `${profile}: outages` });
      await outages(context, profile);
      await forgetTransport(context);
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
