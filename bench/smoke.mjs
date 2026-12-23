// `bench/run smoke`: in one headless browser behind the link, signs in to both products and
// opens SSH, VNC and RDP in each. Each must come to a real picture (frames.mjs, `realPicture`)
// at one remote pixel to a page pixel (rig.mjs, `oneToOne`); a screenshot of each page is kept. Prints a JSON summary; exits 1 unless all six passed (or all of `only`).
//
//   node smoke.mjs CONFIG.json      (bench/run writes CONFIG)

import fs from 'node:fs';
import path from 'node:path';
import { realPicture } from './frames.mjs';
import { PRODUCTS, PROTOCOLS, capabilities, close, describe, launch, linkCounters, oneToOne, open, settle, signIn, sleep } from './rig.mjs';

const cfg = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const log = (msg) => process.stderr.write(`smoke: ${msg}\n`);
// A slow link's first page load alone takes tens of seconds.
const TIMEOUT = 120000;

const out = { ok: false, started: new Date().toISOString(), link_profile: cfg.profile, viewport: cfg.viewport, sessions: [] };
let browser;
try {
  const launched = await launch(cfg);
  browser = launched.browser;
  const { context } = launched;
  out.browser = { name: 'chromium', version: browser.version(), channel: cfg.browser?.channel ?? null, executable: cfg.browser?.executable ?? null, headless: true };
  const start = linkCounters(cfg);
  out.capabilities = await capabilities(context, cfg);
  await signIn(context, cfg, TIMEOUT);
  out.pages = cfg.pages;
  log(`signed in to both products; pages: Salsa ${cfg.pages.salsa.width}×${cfg.pages.salsa.height}, Guacamole ${cfg.pages.guacamole.width}×${cfg.pages.guacamole.height}`);
  const wanted = PROTOCOLS.flatMap((protocol) => Object.keys(PRODUCTS).map((product) => [product, protocol]))
    .filter(([product, protocol]) => !cfg.only?.length || cfg.only.includes(`${product}:${protocol}`));
  for (const [product, protocol] of wanted) {
    {
      const row = { product, protocol, target: cfg.targets[protocol], ok: false };
      out.sessions.push(row);
      let session = null;
      try {
        const t = Date.now();
        // A desktop behind xrdp draws for a moment after it connects.
        session = await open(context, cfg, product, protocol, { timeout: TIMEOUT, quietMs: protocol === 'rdp' ? 2500 : 1500 });
        row.connected = session.connected;
        row.settled = session.settled;
        row.first_picture_ms = session.first_picture_ms === null ? null : Math.round(session.first_picture_ms);
        row.open_bytes = session.open_bytes;
        const one = await oneToOne(session, cfg);
        await settle(session.cast, session.region, { quietMs: 1000, deadlineMs: 10000 });
        const seen = await describe(session);
        const shot = path.join(cfg.out_dir, `${product}-${protocol}.png`);
        await session.page.screenshot({ path: shot });
        row.screenshot = shot;
        row.transport = seen.transport;
        row.egress = seen.egress;
        row.session = seen.session;
        row.display = seen.display;
        row.region = seen.region;
        row.frame = seen.frame;
        row.picture = seen.picture;
        row.real_picture = realPicture(seen.picture ?? { points: 0 }, protocol);
        // One remote pixel to a page pixel, in a box of the viewport's size, read from a picture
        // of the whole page.
        const page = cfg.pages[product];
        row.one_to_one = one.ok && seen.frame?.width === page.width && seen.frame?.height === page.height;
        row.seconds = +((Date.now() - t) / 1000).toFixed(1);
        row.ok = row.connected && row.settled && row.real_picture && row.one_to_one;
      } catch (e) {
        row.error = String(e?.message ?? e).split('\n')[0];
        if (session) await session.page.screenshot({ path: path.join(cfg.out_dir, `${product}-${protocol}-failed.png`) }).catch(() => {});
      } finally {
        if (session) await close(session).catch(() => {});
      }
      log(`${product} ${protocol}: ${row.ok ? 'ok' : 'FAILED'}${row.error ? ` (${row.error})` : ''}` +
        `${row.first_picture_ms != null ? `, first picture ${row.first_picture_ms} ms` : ''}` +
        `${row.transport ? `, ${row.transport}` : ''}${row.egress ? `, egress ${row.egress}` : ''}`);
    }
  }
  const end = linkCounters(cfg);
  out.link_bytes = { down: end.down - start.down, up: end.up - start.up, seconds: +((end.t - start.t) / 1000).toFixed(1) };
  out.ok = out.sessions.length === wanted.length && wanted.length > 0 && out.sessions.every((s) => s.ok);
} catch (e) {
  out.error = String(e?.stack ?? e);
  log(`failed: ${out.error}`);
} finally {
  out.finished = new Date().toISOString();
  if (browser) await browser.close().catch(() => {});
  process.stdout.write(JSON.stringify(out));
}
process.exit(out.ok ? 0 : 1);
