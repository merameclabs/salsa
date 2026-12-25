// `bench/run video`: the same scripted scene in each product, one after the other on the same
// link, recorded as the page's own pictures with their true times. bench/run then puts the two
// side by side (ffmpeg), aligned at the click that opens the connection.
//
//   node video.mjs CONFIG.json     (bench/run writes CONFIG; stdout is control.mjs's)
//
// The scene is a clock, not a script that waits: each act happens at its second after the click,
// whether or not the product has caught up. So a product that is slow to show its first picture
// is seen typing into nothing, as a person would be.

import fs from 'node:fs';
import path from 'node:path';
import { control, controlDone } from './control.mjs';
import { PRODUCTS, close, key, launch, open, signIn, sleep } from './rig.mjs';

const cfg = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const log = (msg) => process.stderr.write(`video: ${msg}\n`);
const DESKTOP = { vnc: 'vnc', rdp: 'rdp' };
/** The home page is shown this long before the click. */
const LEAD_MS = 1000;
const LINE = 'echo hello from the benchmark';
const SCROLL = 'for i in $(seq 1 150); do echo "line $i: the quick brown fox jumps over the lazy dog"; sleep 0.02; done';

/** The scene's acts, in ms from the click, and its end. A terminal has no window or video. */
export const SCENE = {
  desktop: { focus: 5500, type: 6000, scroll: 9500, drag: 14000, video: 17500, still: 22500, end: 25500 },
  terminal: { focus: 3500, type: 4000, scroll: 7500, end: 13000 },
};

async function record(context, product, protocol, profile, dir) {
  const p = PRODUCTS[product];
  const scene = DESKTOP[protocol] ? SCENE.desktop : SCENE.terminal;
  fs.mkdirSync(dir, { recursive: true });
  if (DESKTOP[protocol]) await control('scene', { desktop: DESKTOP[protocol], mode: 'type' });
  await control('link', { profile, turn: 40 });
  const page = await context.newPage();
  await page.setViewportSize(cfg.pages[product]);
  const cdp = await context.newCDPSession(page);
  await page.goto(p.home(cfg), { timeout: 90000 });
  const link = p.link(page, cfg.targets[protocol]);
  await link.or(p.signedOut(page)).first().waitFor({ timeout: 90000 });
  if (!(await link.isVisible())) await p.signIn(page, cfg, 90000);
  await link.waitFor({ timeout: 90000 });
  await sleep(500);
  // Every picture of the page, as it comes, into a file, with its time.
  const frames = [];
  cdp.on('Page.screencastFrame', (f) => {
    const name = `${String(frames.length).padStart(6, '0')}.jpg`;
    fs.writeFileSync(path.join(dir, name), Buffer.from(f.data, 'base64'));
    frames.push({ file: name, t: f.metadata.timestamp * 1000 });
    cdp.send('Page.screencastFrameAck', { sessionId: f.sessionId }).catch(() => {});
  });
  await cdp.send('Page.startScreencast', { format: 'jpeg', quality: 80, everyNthFrame: 1 });
  await sleep(LEAD_MS + 300);
  const box = await link.boundingBox();
  const t0 = Date.now();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  const at = (ms) => sleep(Math.max(0, t0 + ms - Date.now()));
  // Where the session's box is in the product's page.
  const region = cfg.boxes[product];
  const acts = async () => {
    await at(scene.focus);
    await page.mouse.click(region.x + 560, region.y + 380);
    await at(scene.type);
    for (const c of LINE) {
      if (c === ' ') await page.keyboard.press('Space');
      else await key(cdp, c);
      await sleep(60);
    }
    await page.keyboard.press('Enter');
    await at(scene.scroll);
    await page.keyboard.type(SCROLL);
    await page.keyboard.press('Enter');
    if (!DESKTOP[protocol]) return;
    await at(scene.drag);
    const m = page.mouse;
    let x = region.x + cfg.terminal.x + 300;
    let y = region.y + cfg.terminal.y + 12;
    // One press, there and back (the measures' drag, `measure.mjs`'s `dragging`, says why).
    await m.move(x, y);
    await m.down();
    for (const dir of [1, -1]) {
      for (let i = 1; i <= 30; i++) {
        await m.move(x + dir * i * 4, y + dir * i * 2);
        await sleep(40);
      }
      x += dir * 120;
      y += dir * 60;
    }
    await m.up();
    await at(scene.video);
    await control('scene', { desktop: DESKTOP[protocol], mode: 'video-over' });
    await at(scene.still);
    await control('scene', { desktop: DESKTOP[protocol], mode: 'video-stop' });
  };
  let failed = null;
  await acts().catch((e) => (failed = String(e.message).split('\n')[0]));
  await at(scene.end);
  await cdp.send('Page.stopScreencast').catch(() => {});
  const info = await page.evaluate(p.info).catch(() => ({}));
  const why = await page.evaluate(p.failed).catch(() => null);
  await close({ product, page, cast: { stop: async () => {} } }).catch(() => {});
  return { product, protocol, profile, dir, t0, lead_ms: LEAD_MS, end_ms: scene.end, frames, crop: { ...cfg.boxes[product], width: cfg.viewport.width, height: cfg.viewport.height }, transport: info.transport ?? null, egress: info.egress ?? null,
    session: info.session ?? null, failed: failed ?? why };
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
  for (const [profile, protocol] of cfg.takes) {
    for (const product of Object.keys(PRODUCTS)) {
      const dir = path.join(cfg.out_dir, 'frames', `${protocol}-${profile}-${product}`);
      const take = await record(context, product, protocol, profile, dir);
      out.takes.push(take);
      log(`${protocol} on ${profile}, ${product}: ${take.frames.length} pictures${take.failed ? `, ${take.failed}` : ''}`);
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
