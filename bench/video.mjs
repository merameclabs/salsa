// `bench/run video`: short clips of both products doing the same thing, one after the other on
// the same link, recorded as the page's own pictures with their true times. bench/run then puts
// each pair side by side (compose.py, ffmpeg), aligned at the clip's zero.
//
//   node video.mjs CONFIG.json     (bench/run writes CONFIG; stdout is control.mjs's)
//
// Each clip shows one thing, and reads its own number out of its own pictures, which the video
// then says under each product (compose.py, `captions`):
//
//   motion  a desktop, with the motion scene in a window (motion.py: a stopwatch, a block that
//           crosses the window, moving bands). Each frame's time code says how old the frame on
//           the page is and how many distinct frames a second were shown.
//   typing  an SSH terminal, with a line typed at a steady pace. Each key's time to the page.
//   open    the connection clicked in the product's home page. The time to its first picture.
//
// Nothing waits for a product: each act comes at its time, whether or not the page has caught up.

import fs from 'node:fs';
import path from 'node:path';
import { control, controlDone } from './control.mjs';
import { codeAge, readCode, typedEdge, typedLatencies } from './frames.mjs';
import { PRODUCTS, close, decode, key, launch, open, signIn, sleep } from './rig.mjs';

const cfg = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const log = (msg) => process.stderr.write(`video: ${msg}\n`);
const DESKTOP = { vnc: 'vnc', rdp: 'rdp' };
/** The line the typing clip types, and the time from one key to the next. */
const LINE = 'echo typed over a link with a long round trip';
const KEY_MS = 110;

/** Each clip: what is shown before its zero and after it (ms), and the part of the session's
 * box the video shows (`view`, in remote pixels; none is the whole box). The motion clip's view
 * is the scene's window with a margin, the typing clip's the terminal's first rows: both at one
 * remote pixel to a video pixel. */
export const CLIPS = {
  motion: { lead: 1500, end: 12000, view: { x: cfg.motion.x - 80, y: cfg.motion.y - 20, width: 640, height: 400 } },
  typing: { lead: 1000, end: LINE.length * KEY_MS + 2500, view: { x: 0, y: 0, width: 640, height: 120 } },
  open: { lead: 800, end: 5000, view: null },
};

/** What the motion clip's pictures say: for each, the time code of the scene's frame it shows
 * (null when it shows none), read where the scene's window is in the page. */
function motionCodes(s, frames) {
  return frames.map((f) => {
    const img = decode(f);
    return readCode(img, s.region.x + cfg.motion.x, s.region.y + cfg.motion.y, img.width / cfg.pages[s.product].width);
  });
}

async function record(context, clip, product, protocol, profile, dir) {
  const c = CLIPS[clip];
  fs.mkdirSync(dir, { recursive: true });
  if (DESKTOP[protocol]) await control('scene', { desktop: DESKTOP[protocol], mode: 'type' });
  await control('link', { profile, turn: 40 });
  // The open itself is recorded from before the click (rig.mjs, `open`): the open clip is that.
  const s = await open(context, cfg, product, protocol, { timeout: 90000, quietMs: 800, pause: Math.max(500, c.lead) });
  const take = { clip, product, protocol, profile, dir, lead_ms: c.lead, end_ms: c.end, zero: s.t0, failed: null };
  const until = (t) => sleep(Math.max(0, t - Date.now()));
  const keys = [];
  try {
    if (clip === 'open') {
      take.first_ms = s.first_picture_ms;
    } else if (clip === 'motion') {
      // The pointer away from the scene's window, as in the measures.
      await s.page.mouse.move(s.region.x + 100, s.region.y + 700);
      await sleep(c.lead);
      s.cast.trim();
      take.zero = (await control('scene', { desktop: DESKTOP[protocol], mode: 'video-over' })).zero;
    } else {
      await s.page.mouse.click(s.region.x + 300, s.region.y + 300);
      await sleep(c.lead);
      s.cast.trim();
      take.zero = Date.now() + 300;
      for (let i = 0; i < LINE.length; i++) {
        await until(take.zero + i * KEY_MS);
        keys.push(Date.now());
        if (LINE[i] === ' ') await s.page.keyboard.press('Space');
        else await key(s.cdp, LINE[i]);
      }
    }
    await until(take.zero + c.end);
  } catch (e) {
    take.failed = String(e.message).split('\n')[0];
  }
  await s.cast.stop();
  if (clip === 'motion') await control('scene', { desktop: DESKTOP[protocol], mode: 'video-stop' }).catch(() => {});
  const frames = s.cast.since(take.zero - c.lead);
  if (clip === 'motion') {
    const codes = motionCodes(s, frames);
    take.readings = frames.map((f, i) => ({ t: f.t, code: codes[i], age: codes[i] === null ? null : codeAge(f.t, codes[i]) }));
  } else if (clip === 'typing' && frames.length > 0) {
    const row = { x: s.region.x, y: s.region.y, width: s.region.width, height: 200 };
    const before = decode(frames[0]);
    const edges = frames.map((f) => ({ t: f.t, x: typedEdge(decode(f), before, row) }));
    const times = typedLatencies(edges, keys);
    take.keys = keys.map((t, i) => ({ t, ms: times[i] }));
  }
  take.frames = frames.map((f, i) => {
    const file = `${String(i).padStart(6, '0')}.jpg`;
    fs.writeFileSync(path.join(dir, file), Buffer.from(f.data, 'base64'));
    return { file, t: f.t };
  });
  const view = c.view ?? { x: 0, y: 0, width: cfg.viewport.width, height: cfg.viewport.height };
  take.crop = { x: Math.round(s.region.x) + view.x, y: Math.round(s.region.y) + view.y, width: view.width, height: view.height };
  const info = await s.page.evaluate(PRODUCTS[product].info).catch(() => ({}));
  take.failed ??= await s.page.evaluate(PRODUCTS[product].failed).catch(() => null);
  Object.assign(take, { transport: info.transport ?? null, egress: info.egress ?? null, session: info.session ?? null });
  s.cast.frames = [];
  await close(s).catch(() => {});
  return take;
}

const out = { started: new Date().toISOString(), takes: [] };
let browser;
let failed = null;
try {
  const launched = await launch(cfg);
  browser = launched.browser;
  const { context } = launched;
  out.browser = { name: 'chromium', version: browser.version(), channel: cfg.browser?.channel ?? null };
  await signIn(context, cfg, 90000);
  // One open of each that isn't recorded, on the unshaped link: the browser's cache as a
  // person's who has used the product before.
  await control('link', { profile: 'lan' });
  for (const protocol of [...new Set(cfg.takes.map((t) => t[1]))]) {
    for (const product of Object.keys(PRODUCTS)) await close(await open(context, cfg, product, protocol, { timeout: 90000, quietMs: 800 }));
  }
  for (const [clip, protocol, profile] of cfg.takes) {
    for (const product of Object.keys(PRODUCTS)) {
      const dir = path.join(cfg.out_dir, 'frames', `${clip}-${protocol}-${profile}-${product}`);
      const take = await record(context, clip, product, protocol, profile, dir);
      out.takes.push(take);
      log(`${clip}, ${protocol} on ${profile}, ${product}: ${take.frames.length} pictures${take.failed ? `, ${take.failed}` : ''}`);
      fs.writeFileSync(cfg.out, JSON.stringify(out));
    }
  }
} catch (e) {
  failed = String(e?.stack ?? e);
  out.error = failed;
  log(`failed: ${failed}`);
} finally {
  fs.writeFileSync(cfg.out, JSON.stringify(out));
  await control('link', { profile: 'lan' }).catch(() => {});
  for (const desktop of Object.values(DESKTOP)) await control('scene', { desktop, mode: 'type' }).catch(() => {});
  if (browser) await browser.close().catch(() => {});
  controlDone();
}
process.exit(failed ? 1 : 0);
